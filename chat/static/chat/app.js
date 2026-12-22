'use strict';

// cedar-chat's main page. Plain JavaScript, no build step. Talks only to /api on this origin.
//
// The page shows what lets a reader trust a run they did not watch:
//   - the plan Cedar commits to before it starts (a `plan` event); until the run starts the steps
//     are editable and "Looks good, start" sends them back (POST /api/turns/{id}/plan);
//   - a row per tool call, with the call's output as a card;
//   - approval cards for risky calls (`approval.required` / `approval.resolved`), answered with
//     POST /api/turns/{id}/approvals/{approval_id};
//   - the model's reasoning as a folded "Thought for N s" (`assistant.reasoning`);
//   - [n] in Cedar's prose and in the document it wrote linked to the pages and files it read;
//   - what the turn cost, when the server prices tokens (`usage.cost_usd`), and a sandbox line
//     from `run.started`.
// A server that sends none of these events shows none of the blocks. See chat/REDESIGN.md.
//
// This file holds the markdown renderer, the API and token helpers, the cards, the event loop
// and the chrome. Where a turn's pieces go on the page is ledger.js's business: say on the left,
// show on the right, and on a phone the results as the page with the conversation in a sheet.
// It registers its functions in `cedarLayouts`; the ones this file calls are named below.

const $ = (id) => document.getElementById(id);
const els = {
  app: $('app'), title: $('title'), titleInput: $('title-input'), when: $('when'), status: $('status'), statusText: $('status-text'),
  stop: $('stop'), newChat: $('new-chat'), newChatDivider: $('new-chat-divider'), deleteChat: $('delete-chat'),
  filesBtn: $('files-btn'), filesDialog: $('files-dialog'), filesList: $('files-list'),
  agentBtn: $('agent-btn'), agentBadge: $('agent-badge'), inboxBtn: $('inbox-btn'),
  chatsBtn: $('chats-btn'), drawer: $('drawer'), drawerClose: $('drawer-close'), backdrop: $('backdrop'), recents: $('recents'),
  sheetHandle: $('sheet-handle'), sheetLine: $('sheet-line'), sheetToggle: $('sheet-toggle'), stageBadge: $('stage-badge'),
  setupResume: $('setup-resume'),
  cost: $('cost'), costFull: $('cost-full'), runDetails: $('run-details'),
  renameItem: $('rename-item'), homeRecents: $('home-recents'), allChats: $('all-chats'), greeting: $('greeting'),
  // The two panes.
  talk: $('talk'), notes: $('notes'), splitter: $('splitter'),
  stage: $('stage'), stageBody: $('stage-body'), stageEmpty: $('stage-empty'),
  hero: $('hero'), slip: document.querySelector('.slip'),
  composer: $('composer'), input: $('input'), send: $('send'), model: $('model'), reasoning: $('reasoning'),
  toast: $('toast'), tokenDialog: $('token-dialog'), tokenForm: $('token-form'),
  tokenInput: $('token-input'), tokenMessage: $('token-message'),
};

const TERMINAL = new Set(['run.completed', 'run.failed', 'run.cancelled']);
const ACTIVE = new Set(['queued', 'running']);
const TOKEN_KEY = 'cedar-chat-token';
const DOC_RE = /\.(md|markdown|txt)$/i;
const NO_MODELS = () => tr('v3.noModels');

// The layout, and the functions it brings.
const layout = cedarLayouts.ledger;
const {
  startTurn, placeNote, placeCard, focusCard, addStep, stepFilled, documentFilled,
  showPlan, planChanged, placeDecision, renderSources, putClosing, closeTurn, restOnResult,
  chromeChanged, conversationsChanged, clearTurns, setPane, updateTabs,
  openDrawer, closeDrawer, drawerOpen, narrowChanged, bindLayout,
} = layout;
const narrow = matchMedia(layout.narrow);
/** The elements that scroll: the one the notes are in, and the one the cards are in. */
const scrollers = layout.scrollers();

const state = {
  config: { auth_required: false },
  noModels: false,     // cedar has no model registered: messages can't be sent yet
  onPage: false,       // the Agents, Actions or What Cedar knows page is open over the chat
  conversations: [],
  current: null,
  views: new Map(),   // turn id -> view
  order: [],          // turn ids, oldest first
  activeTurn: null,
  sending: false,
  loadToken: 0,
  unseen: 0,          // cards that landed on the stage while a narrow screen showed the conversation
};

// -- small helpers -----------------------------------------------------------------------------

function escapeHtml(s) {
  return String(s).replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' })[c]);
}

function h(tag, className, html) {
  const el = document.createElement(tag);
  if (className) el.className = className;
  if (html !== undefined) el.innerHTML = html;
  return el;
}

/** An element whose text is set safely (tool output is untrusted). */
function t(tag, className, text) {
  const el = h(tag, className);
  el.textContent = text ?? '';
  return el;
}

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

let toastTimer;
function toast(message) {
  els.toast.textContent = message;
  // The toast is a popover so it can sit in the top layer: re-showing it puts it
  // above any modal dialog (settings, files) opened since, instead of behind it.
  if (els.toast.showPopover) {
    if (els.toast.matches(':popover-open')) els.toast.hidePopover();
    els.toast.showPopover();
    void els.toast.offsetWidth; // start the fade-in from the hidden state
  }
  els.toast.classList.add('show');
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => els.toast.classList.remove('show'), 4000);
}

function storage(op, key, value) {
  try {
    if (op === 'get') return localStorage.getItem(key);
    if (op === 'set') localStorage.setItem(key, value);
    if (op === 'del') localStorage.removeItem(key);
  } catch { /* storage unavailable: the value then lasts for this page only */ }
  return null;
}

let memoryToken = storage('get', TOKEN_KEY);

async function copyText(text, button) {
  try {
    await navigator.clipboard.writeText(text);
    if (button) {
      const old = button.textContent;
      button.textContent = tr('v3.copied');
      setTimeout(() => { button.textContent = old; }, 1500);
    }
  } catch {
    toast(tr('v3.copyFailed'));
  }
}

const fmtMs = (ms) => (typeof ms !== 'number' ? '' : ms < 1000 ? `${cedarI18n.number(ms)} ms`
  : `${cedarI18n.number(ms / 1000, { minimumFractionDigits: 1, maximumFractionDigits: 1 })} s`);
const fmtTime = (iso) => new Date(iso || Date.now()).toLocaleTimeString(cedarI18n.locale, { hour: '2-digit', minute: '2-digit' });

/** A card's meta line: what it says for everyone (`label`), and how long the call took, which
 *  only shows in expert mode (`.dbg`). */
function metaEl(label, ms) {
  const el = t('span', '', label || '');
  const took = fmtMs(ms);
  if (took) el.append(t('span', 'dbg', label ? ` · ${took}` : took));
  return el;
}

/** Whether a scrolling element is at (or within `slack` of) its end: the reader is following along. */
const nearEnd = (el, slack = 160) => el.scrollHeight - el.scrollTop - el.clientHeight < slack;

// -- markdown (same renderer as /v1/app.js) ----------------------------------------------------

function renderInline(text) {
  const slots = [];
  const stash = (html) => `\u0000${slots.push(html) - 1}\u0000`;
  const link = (href, label) => `<a href="${escapeHtml(href)}" target="_blank" rel="noopener noreferrer">${label}</a>`;
  let s = text.replace(/`([^`\n]+)`/g, (_, code) => stash(`<code>${escapeHtml(code)}</code>`));
  // ![caption](chart.png) for a workspace image becomes a placeholder that image-view.js fills in.
  s = s.replace(/!\[([^\]\n]*)\]\(([^)\s]+)\)/g, (m, alt, href) => {
    const image = cedarImages.markdown(alt, href);
    return image ? stash(image) : m;
  });
  s = s.replace(/\[([^\]\n]+)\]\(([^)\s]+)\)/g, (m, label, href) =>
    /^(https?:|mailto:)/i.test(href) ? stash(link(href, escapeHtml(label))) : m);
  s = s.replace(/\bhttps?:\/\/[^\s<>()]+[^\s<>().,;:!?'"*_]/g, (url) => stash(link(url, escapeHtml(url))));
  s = escapeHtml(s);
  s = s.replace(/\*\*(?=\S)([^*]+?)\*\*/g, '<strong>$1</strong>').replace(/__(?=\S)([^_]+?)__/g, '<strong>$1</strong>');
  s = s.replace(/(^|[^*\w])\*(?=\S)([^*\n]+?)\*(?!\w)/g, '$1<em>$2</em>');
  s = s.replace(/(^|[^_\w])_(?=\S)([^_\n]+?)_(?!\w)/g, '$1<em>$2</em>');
  s = s.replace(/~~(?=\S)([^~]+?)~~/g, '<del>$1</del>');
  return s.replace(/\u0000(\d+)\u0000/g, (_, i) => slots[Number(i)]);
}

const RE = {
  fence: /^\s*(`{3,}|~{3,})\s*([\w+#.-]*)/,
  heading: /^(#{1,6})\s+(.*?)\s*#*\s*$/,
  hr: /^\s*([-*_])(\s*\1){2,}\s*$/,
  quote: /^\s*>/,
  item: /^(\s*)([-*+]|\d{1,9}[.)])\s+(.*)$/,
  tableSep: /^\s*\|?\s*:?-{2,}:?\s*(\|\s*:?-{2,}:?\s*)*\|?\s*$/,
};
const indentOf = (line) => line.match(/^\s*/)[0].replace(/\t/g, '    ').length;
const isTableStart = (lines, i) => lines[i].includes('|') && i + 1 < lines.length && RE.tableSep.test(lines[i + 1]);
const isBlockStart = (lines, i) => {
  const l = lines[i];
  return RE.fence.test(l) || RE.heading.test(l) || RE.hr.test(l) || RE.quote.test(l) || RE.item.test(l) || isTableStart(lines, i);
};
function splitRow(line) {
  let s = line.trim();
  if (s.startsWith('|')) s = s.slice(1);
  if (s.endsWith('|') && !s.endsWith('\\|')) s = s.slice(0, -1);
  return s.split(/(?<!\\)\|/).map((c) => c.trim().replace(/\\\|/g, '|'));
}
function codeBlock(code, lang) {
  return `<div class="code"><div class="code-head"><span>${escapeHtml(lang || 'text')}</span>` +
    `<button type="button" class="copy-btn" data-copy-code>${escapeHtml(tr('v3.copy'))}</button></div>` +
    `<pre><code>${escapeHtml(code)}</code></pre></div>`;
}
function parseList(lines, start) {
  const base = indentOf(lines[start]);
  const ordered = /^\d/.test(lines[start].trim());
  const startNum = ordered ? parseInt(lines[start].trim(), 10) : 1;
  const items = [];
  let i = start;
  while (i < lines.length) {
    const line = lines[i];
    if (!line.trim()) {
      let j = i + 1;
      while (j < lines.length && !lines[j].trim()) j++;
      if (j < lines.length && indentOf(lines[j]) >= base && (RE.item.test(lines[j]) || indentOf(lines[j]) > base)) {
        if (indentOf(lines[j]) > base) items[items.length - 1].rest.push('');
        i = j;
        continue;
      }
      break;
    }
    const ind = indentOf(line);
    const m = line.match(RE.item);
    if (m && ind === base) items.push({ text: [m[3]], rest: [] });
    else if (ind > base && items.length) {
      const item = items[items.length - 1];
      if (!item.rest.length && !RE.item.test(line) && !RE.fence.test(line)) item.text.push(line.trim());
      else item.rest.push(line.slice(Math.min(ind, base + 2)));
    } else if (!m && ind <= base && items.length && !isBlockStart(lines, i)) items[items.length - 1].text.push(line.trim());
    else break;
    i++;
  }
  const body = items.map((it) => `<li>${renderInline(it.text.join(' '))}${it.rest.length ? renderMarkdown(it.rest.join('\n')) : ''}</li>`).join('');
  return [ordered ? `<ol${startNum !== 1 ? ` start="${startNum}"` : ''}>${body}</ol>` : `<ul>${body}</ul>`, i];
}
function renderTable(lines, start) {
  const head = splitRow(lines[start]);
  const align = splitRow(lines[start + 1]).map((c) => c.startsWith(':') && c.endsWith(':') ? 'center' : c.endsWith(':') ? 'right' : '');
  const cell = (tag, text, k) => `<${tag}${align[k] ? ` style="text-align:${align[k]}"` : ''}>${renderInline(text)}</${tag}>`;
  let i = start + 2;
  const rows = [];
  while (i < lines.length && lines[i].trim() && lines[i].includes('|')) {
    const cells = splitRow(lines[i++]);
    rows.push(`<tr>${head.map((_, k) => cell('td', cells[k] ?? '', k)).join('')}</tr>`);
  }
  return [`<div class="table-wrap"><table><thead><tr>${head.map((t, k) => cell('th', t, k)).join('')}</tr></thead><tbody>${rows.join('')}</tbody></table></div>`, i];
}
function renderMarkdown(src) {
  const lines = String(src).replace(/\u0000/g, '').replace(/\r\n?/g, '\n').split('\n');
  const out = [];
  let i = 0;
  while (i < lines.length) {
    const line = lines[i];
    let m;
    if (!line.trim()) { i++; continue; }
    if ((m = line.match(RE.fence))) {
      const close = new RegExp(`^\\s*${m[1][0] === '`' ? '`' : '~'}{${m[1].length},}\\s*$`);
      const code = [];
      const pad = indentOf(line);
      for (i++; i < lines.length && !close.test(lines[i]); i++) code.push(lines[i].slice(Math.min(pad, indentOf(lines[i]))));
      i++;
      out.push(codeBlock(code.join('\n'), m[2]));
    } else if ((m = line.match(RE.heading))) { out.push(`<h${m[1].length}>${renderInline(m[2])}</h${m[1].length}>`); i++; }
    else if (RE.hr.test(line)) { out.push('<hr>'); i++; }
    else if (RE.quote.test(line)) {
      const quoted = [];
      while (i < lines.length && RE.quote.test(lines[i])) quoted.push(lines[i++].replace(/^\s*> ?/, ''));
      out.push(`<blockquote>${renderMarkdown(quoted.join('\n'))}</blockquote>`);
    } else if (isTableStart(lines, i)) { const [html, next] = renderTable(lines, i); out.push(html); i = next; }
    else if (RE.item.test(line)) { const [html, next] = parseList(lines, i); out.push(html); i = next; }
    else {
      const para = [lines[i++].trim()];
      while (i < lines.length && lines[i].trim() && !isBlockStart(lines, i)) para.push(lines[i++].trim());
      out.push(`<p>${para.map(renderInline).join('<br>')}</p>`);
    }
  }
  return out.join('');
}

// -- API ---------------------------------------------------------------------------------------

let tokenPrompt = null;
function askToken(rejected) {
  if (!tokenPrompt) {
    tokenPrompt = new Promise((resolve) => {
      els.tokenMessage.textContent = rejected
        ? tr('v3.token.rejected')
        : tr('v3.token.required');
      els.tokenInput.value = '';
      els.tokenForm.onsubmit = () => {
        memoryToken = els.tokenInput.value.trim();
        storage('set', TOKEN_KEY, memoryToken);
        tokenPrompt = null;
        resolve();
      };
      els.tokenDialog.addEventListener('cancel', (e) => e.preventDefault(), { once: true });
      els.tokenDialog.showModal();
    });
  }
  return tokenPrompt;
}
const authHeaders = () => (memoryToken ? { Authorization: `Bearer ${memoryToken}` } : {});
async function api(method, path, body) {
  const headers = authHeaders();
  if (body !== undefined) headers['Content-Type'] = 'application/json';
  const res = await fetch(`/api${path}`, { method, headers, body: body === undefined ? undefined : JSON.stringify(body) });
  if (res.status === 401) { await askToken(true); return api(method, path, body); }
  if (res.status === 204) return null;
  const data = await res.json().catch(() => null);
  if (!res.ok) throw new Error(data?.error?.message || tr('v3.requestFailed', { status: String(res.status) }));
  return data;
}

// -- what each tool is -------------------------------------------------------------------------

function workspacePath(path) {
  if (typeof path !== 'string') return null;
  let p = path.trim();
  if (p.startsWith('/workspace/')) p = p.slice('/workspace/'.length);
  else if (p.startsWith('./')) p = p.slice(2);
  if (!p || p.startsWith('/') || p.split('/').some((part) => !part || part === '.' || part === '..')) return null;
  return p;
}

const firstLine = (s) => String(s || '').split('\n').find((l) => l.trim()) || '';

// How each tool reads as a step ("Ran ls" / "Running ls") and in a card's title, and what its
// one-line subject is. `doing` and `did` are catalog keys of phrases around a {subject}, since
// German and French put the subject elsewhere in the sentence. `code` marks a subject that is code.
// Tools not listed fall back to their name.
const TOOLS = {
  web_search: { doing: 'v3.tool.searching', did: 'v3.tool.searched', subject: (i) => tr('v3.quoted', { text: i.query || '' }), icon: 'search' },
  bash: { doing: 'v3.tool.running', did: 'v3.tool.ran', subject: (i) => `$ ${firstLine(i.command)}`, code: true, icon: 'terminal' },
  run_python: { doing: 'v3.tool.running', did: 'v3.tool.ran', subject: (i) => firstLine(i.code), code: true, icon: 'python' },
  read_file: { doing: 'v3.tool.reading', did: 'v3.tool.read', subject: (i) => i.path, icon: 'file' },
  read_document: { doing: 'v3.tool.reading', did: 'v3.tool.read', subject: (i) => i.path, icon: 'file' },
  fetch_url: { doing: 'v3.tool.fetching', did: 'v3.tool.fetched', subject: (i) => i.url, icon: 'globe' },
  download_file: { doing: 'v3.tool.downloading', did: 'v3.tool.downloaded', subject: (i) => (i.path ? `${i.url} → ${i.path}` : i.url), icon: 'download' },
  write_file: { doing: 'v3.tool.writing', did: 'v3.tool.wrote', subject: (i) => i.path, icon: 'doc' },
  generate_pdf: { doing: 'v3.tool.writing', did: 'v3.tool.wrote', subject: (i) => i.path, icon: 'doc' },
  generate_chart: { doing: 'v3.tool.drawing', did: 'v3.tool.drew', subject: (i) => i.path, icon: 'chart' },
  generate_speech: { doing: 'v3.tool.recording', did: 'v3.tool.recorded', subject: (i) => i.path, icon: 'sound' },
  weather_forecast: {
    doing: 'v3.tool.checkingWeather',
    did: 'v3.tool.checkedWeather',
    subject: (i) => i.location || (i.latitude != null ? `${i.latitude}, ${i.longitude}` : ''),
    icon: 'weather',
  },
  show_map: { doing: 'v3.tool.mapping', did: 'v3.tool.mapped', subject: (i) => mapSubject(i), icon: 'map' },
  show_recipe: { doing: 'v3.tool.writingUp', did: 'v3.tool.wroteUp', subject: (i) => i.title, icon: 'recipe' },
  plan_trip: { doing: 'v3.tool.planning', did: 'v3.tool.planned', subject: (i) => tripSubject(i), icon: 'trip' },
  compare_stocks: { doing: 'v3.tool.lookingUp', did: 'v3.tool.lookedUp', subject: (i) => stocksSubject(i), icon: 'stocks' },
  search_products: { doing: 'v3.tool.shopping', did: 'v3.tool.shopped', subject: (i) => (typeof i.query === 'string' ? i.query : ''), icon: 'shop' },
  search_flights: { doing: 'v3.tool.searchingFlights', did: 'v3.tool.searchedFlights', subject: (i) => flightsSubject(i), icon: 'plane' },
  ask_user: { doing: 'v3.tool.asking', did: 'v3.tool.asked', subject: (i) => questionsSubject(i), icon: 'question' },
  remember: { doing: 'v3.tool.remembering', did: 'v3.tool.remembered', subject: (i) => (typeof i.text === 'string' ? i.text : ''), icon: 'memory' },
  forget: { doing: 'v3.tool.forgetting', did: 'v3.tool.forgot', subject: () => '', icon: 'memory' },
};

/** A step phrase (`key`, e.g. "Ran {subject}") as HTML around `subjectHtml`. */
function phraseHtml(key, subjectHtml) {
  const [before, after = ''] = tr(key, { subject: '\u0000' }).split('\u0000');
  return `${escapeHtml(before)}${subjectHtml}${escapeHtml(after)}`.trim();
}

/** The same as plain text. */
const phraseText = (key, subject) => (subject ? tr(key, { subject }) : tr(key, { subject: '' }).replace(/\s{2,}/g, ' ')).trim();

const ICONS = {
  search: '<circle cx="11" cy="11" r="6"/><path d="M20 20l-4.5-4.5"/>',
  terminal: '<path d="M5 7l5 5-5 5M12 17h7"/>',
  python: '<path d="M8 4h8v5H8zM8 15h8v5H8zM4 9h16v6H4z"/>',
  file: '<path d="M7 3h7l5 5v13H7z"/><path d="M14 3v5h5M10 13h5M10 17h5"/>',
  globe: '<circle cx="12" cy="12" r="9"/><path d="M3 12h18M12 3a14 14 0 0 1 0 18M12 3a14 14 0 0 0 0 18"/>',
  download: '<path d="M12 4v11M7 10l5 5 5-5M5 20h14"/>',
  doc: '<path d="M6 3h9l4 4v14H6z"/><path d="M9 11h7M9 15h7M9 7h3"/>',
  chart: '<path d="M4 20h16M7 16V9M12 16V5M17 16v-6"/>',
  weather: '<path d="M7 17a4 4 0 1 1 1-7.9A5.5 5.5 0 0 1 18.5 11 3 3 0 0 1 18 17z"/>',
  map: '<path d="M3 6l6-2 6 2 6-2v14l-6 2-6-2-6 2z"/><path d="M9 4v14M15 6v14"/>',
  recipe: '<path d="M6 3v7a3 3 0 0 0 6 0V3M9 3v18M18 3c-2 1-3 3-3 7h3v11"/>',
  trip: '<circle cx="6" cy="18" r="2"/><circle cx="18" cy="6" r="2"/><path d="M8 17h5a3 3 0 0 0 0-6h-2a3 3 0 0 1 0-6h5"/>',
  stocks: '<path d="M3 17l5-5 4 3 5-7 4 4"/><path d="M17 8h4v4"/>',
  shop: '<path d="M5 8h14l-1 12H6zM9 8V6a3 3 0 0 1 6 0v2"/>',
  plane: '<path d="M12 2c.8 0 1.5.7 1.5 1.5V9l7.5 4.5V16l-7.5-2.5V18l2 1.5V21L12 20l-3.5 1v-1.5l2-1.5v-4.5L3 16v-2.5L10.5 9V3.5C10.5 2.7 11.2 2 12 2z"/>',
  memory: '<path d="M9.2 16.5c0-2-3.2-3.9-3.2-7.4a6 6 0 0 1 12 0c0 3.5-3.2 5.4-3.2 7.4z"/><path d="M9.4 19.2h5.2M10.5 21.7h3M12 6.1a3 3 0 0 0-3 3"/>',
  question: '<circle cx="12" cy="12" r="9"/><path d="M9.5 9.5a2.5 2.5 0 1 1 3.5 2.3c-.7.4-1 1-1 1.7M12 17h.01"/>',
  sound: '<path d="M4 9v6h4l5 4V5L8 9zM16.5 8.5a5 5 0 0 1 0 7M19 6a8.5 8.5 0 0 1 0 12"/>',
  image: '<rect x="3" y="5" width="18" height="14" rx="2"/><circle cx="9" cy="10" r="1.5"/><path d="M21 16l-5-5-9 8"/>',
  tool: '<path d="M14 4a4 4 0 0 0 5 5l-9 9a2.5 2.5 0 0 1-3.5-3.5l9-9z"/><path d="M5 19l1-1"/>',
};
const icon = (name) => `<svg viewBox="0 0 24 24" aria-hidden="true">${ICONS[name] || ICONS.tool}</svg>`;

/** What a search_flights call is about: "SFO → MUC", several airports joined with "/". */
function flightsSubject(input) {
  const side = (v) => (Array.isArray(v) ? v : typeof v === 'string' ? v.split(',') : [])
    .map((c) => (typeof c === 'string' ? c.trim() : '')).filter(Boolean).join('/');
  return `${side(input.from) || '?'} → ${side(input.to) || '?'}`;
}

/** What a compare_stocks call is about: its symbols. */
function stocksSubject(input) {
  const symbols = Array.isArray(input.symbols) ? input.symbols : [input.symbols];
  return symbols.filter((s) => typeof s === 'string').join(' · ');
}

/** What an ask_user call is about: each question's header, else the question itself. */
function questionsSubject(input) {
  const questions = Array.isArray(input.questions) ? input.questions : [];
  return questions.map((q) => q?.header || q?.question).filter(Boolean).join(' · ');
}

/** What a plan_trip call is about: its title, else "from → to". */
function tripSubject(input) {
  if (input.title) return input.title;
  const end = (e) => (typeof e === 'string' ? e : e?.label || e?.location || (e ? `${e.latitude}, ${e.longitude}` : '?'));
  return `${end(input.from)} → ${end(input.to)}`;
}

/** What a show_map call is about: its title, else the places it names. */
function mapSubject(input) {
  if (input.title) return input.title;
  const places = Array.isArray(input.markers) ? input.markers : [];
  return places.map((m) => m?.location || m?.label || `${m?.latitude}, ${m?.longitude}`).join(' · ');
}

// Tools whose `path` input is a file they write, so a finished call gets View and Download buttons.
const FILE_TOOLS = new Set(['write_file', 'generate_pdf', 'generate_chart', 'generate_speech', 'download_file']);
// Tools whose result is drawn as a widget (map-view.js and friends), which keeps state once built.
const WIDGETS = {
  show_map: { lib: () => cedarMap, waiting: 'v3.widget.locating', count: (s) => tr('v3.count.places', { count: s.markers.length }) },
  weather_forecast: { lib: () => cedarWeather, waiting: 'v3.widget.checkingWeather', count: (s) => tr('v3.count.days', { count: s.days.length }) },
  show_recipe: { lib: () => cedarRecipe, waiting: 'v3.widget.findingPhoto', count: (s) => tr('v3.count.steps', { count: s.steps.length }) },
  plan_trip: { lib: () => cedarTransit, waiting: 'v3.widget.findingRoutes', count: (s) => tr('v3.count.ways', { count: s.options.length }) },
  compare_stocks: { lib: () => cedarStocks, waiting: 'v3.widget.readingPrices', count: (s) => tr('v3.count.stocks', { count: s.stocks.length }) },
  search_products: { lib: () => cedarProducts, waiting: 'v3.widget.searchingStore', count: (s) => tr('v3.count.options', { count: s.options.length }) },
  search_flights: {
    lib: () => cedarFlights,
    waiting: 'v3.widget.searchingFlights',
    count: (s) => (s.kind === 'booking' ? tr('v3.count.sellers', { count: s.sellers.length }) : tr('v3.count.flights', { count: s.options.length })),
  },
  // Drawn from the call's data rather than its output, which only says where the picture went.
  generate_chart: { lib: () => cedarChart, waiting: 'v3.widget.drawing', count: () => tr('v3.saved') },
};

const subjectOf = (tool) => (TOOLS[tool.name]?.subject(tool.input || {}) || '').trim();

/** "Ran <code>$ ls</code>", "Searching “x”", or the bare tool name: HTML for a step or card title. */
function toolHtml(tool, done) {
  const spec = TOOLS[tool.name];
  if (!spec) return done ? escapeHtml(tool.name) : phraseHtml('v3.tool.running', escapeHtml(tool.name));
  const subject = subjectOf(tool);
  const subjectHtml = spec.code ? `<code>${escapeHtml(subject)}</code>` : escapeHtml(subject);
  return phraseHtml(done ? spec.did : spec.doing, subjectHtml);
}

/** The same, as plain text, for the header's status and tooltips. */
function toolText(tool, done) {
  const spec = TOOLS[tool.name];
  if (!spec) return done ? tool.name : phraseText('v3.tool.running', tool.name);
  return phraseText(done ? spec.did : spec.doing, subjectOf(tool));
}

/** A tool call that produces a document: a Markdown/text file, or a PDF made from Markdown. */
function isDocument(tool) {
  const { path, format } = tool.input || {};
  if (typeof path !== 'string') return false;
  if (tool.name === 'write_file') return DOC_RE.test(path);
  return tool.name === 'generate_pdf' && (!format || format === 'markdown');
}

/** Brave results as cedar formats them: "1. Title\n   url (age)\n   snippet". */
function parseSearchResults(output) {
  const results = [];
  for (const block of String(output || '').split(/\n\s*\n/)) {
    const lines = block.split('\n').map((l) => l.trim()).filter(Boolean);
    const m = lines[0]?.match(/^\d+\.\s+(.*)$/);
    if (!m || !lines[1]) continue;
    const u = lines[1].match(/^(\S+)(?:\s+\((.+)\))?$/);
    results.push({ title: m[1], url: u?.[1] || '', age: u?.[2] || '', snippet: lines.slice(2).join(' ') });
  }
  return results;
}

function hostOf(url) { try { return new URL(url).hostname.replace(/^www\./, ''); } catch { return url; } }

/** A link for http(s) URLs only; anything else (tool output is untrusted) stays plain text. */
function linkHtml(url, label) {
  const text = escapeHtml(label ?? url);
  return /^https?:\/\//i.test(url) ? `<a href="${escapeHtml(url)}" target="_blank" rel="noopener noreferrer">${text}</a>` : text;
}

// -- one card per tool call (where it goes is the layout's) --------------------------------------

function downloadLink(path, primary) {
  const b = h('button', `copy-btn${primary ? ' primary' : ''}`, escapeHtml(tr('v3.download')));
  b.type = 'button';
  b.title = tr('v3.downloadPath', { path });
  b.addEventListener('click', () => downloadFile(path, b));
  return b;
}

/** Rendered Markdown with the workspace images it refers to. */
function markdownEl(text, onLoad) {
  const md = h('div', 'md', renderMarkdown(text));
  cedarImages.hydrate(md, onLoad ? { onLoad } : undefined);
  return md;
}

/** A labelled block of output (a command's result, a fetched page, …). */
function outputBlock(text, label, extraClass) {
  const frag = document.createDocumentFragment();
  if (label) frag.append(t('div', 'out-label', label));
  frag.append(t('pre', `out${extraClass ? ` ${extraClass}` : ''}`, text));
  return frag;
}

/** The kind of card a tool call gets: doc, widget, file, trace, or none (its result lives elsewhere). */
function cardKind(tool) {
  if (tool.name === 'ask_user') return tool.is_error ? 'trace' : 'none'; // the questions are a form in the conversation
  if (isDocument(tool) && tool.is_error !== true) return 'doc';
  if (WIDGETS[tool.name] && tool.is_error !== true) return 'widget';
  if (FILE_TOOLS.has(tool.name) && tool.is_error !== true) return 'file';
  // A tool that printed charts (`[chart] {spec}` lines, see chart-view.js) gets them drawn.
  if (tool.output !== undefined && !tool.is_error && cedarChart.fromOutput(tool.output).charts.length) return 'charts';
  return 'trace';
}

/** After a picture or map in a card loads: stay at the end if the reader was there. */
function keepStageAtEnd() {
  if (nearEnd(scrollers.cards, 240)) scrollers.cards.scrollTop = scrollers.cards.scrollHeight;
}

function cardHead(iconName, titleHtml, { meta, actions, chevron } = {}) {
  const head = h('div', 'card-head');
  head.append(h('span', 'ico', icon(iconName)));
  if (chevron) head.insertAdjacentHTML('beforeend', '<svg class="chev" viewBox="0 0 24 24" aria-hidden="true"><path d="M9 6l6 6-6 6"/></svg>');
  const ttl = h('span', 'ttl', titleHtml);
  head.append(ttl);
  const m = h('span', 'meta');
  if (meta) m.append(...(Array.isArray(meta) ? meta : [meta]));
  head.append(m);
  if (actions?.length) { const a = h('span', 'acts'); a.append(...actions); head.append(a); }
  return head;
}

const spinnerMeta = (text) => { const s = document.createDocumentFragment(); s.append(h('span', 'spinner'), t('span', '', text)); return s; };

/** The card for a tool call (`tool.card` once made); `fillCard` draws its current state. */
function cardFor(tool) {
  if (tool.card) return tool.card;
  const card = h('article', 'card');
  card.dataset.tool = tool.id;
  card.cedarTool = tool;
  tool.card = card;
  fillCard(tool);
  return card;
}

function fillCard(tool) {
  const card = tool.card;
  const kind = cardKind(tool);
  const done = tool.output !== undefined;
  const err = done && tool.is_error;
  card.className = `card ${kind}${!done ? ' running' : ''}${err ? ' err' : ''}${tool.open ? ' open' : ''}`;
  card.textContent = '';
  if (kind === 'none') { card.hidden = true; return; }
  card.hidden = false;
  if (kind === 'doc') return fillDocument(tool, card, done);
  if (kind === 'widget') return fillWidget(tool, card, done);
  if (kind === 'file') return fillFile(tool, card, done);
  if (kind === 'charts') return fillCharts(tool, card);
  return fillTrace(tool, card, done);
}

/** A tool that printed charts: the charts, and the rest of its output folded under them. */
function fillCharts(tool, card) {
  const { charts, text } = cedarChart.fromOutput(tool.output);
  card.classList.add('widget'); // laid out like the other widget cards
  tool.chartEls ??= charts.map((spec) => cedarChart.element(spec));
  tool.reportEl ??= cedarChart.report(text);
  const meta = metaEl(tr('v3.count.charts', { count: charts.length }), tool.duration_ms);
  card.append(cardHead(TOOLS[tool.name]?.icon || 'chart', toolHtml(tool, true), { meta }));
  const body = h('div', 'card-body');
  body.append(...tool.chartEls, tool.reportEl);
  card.append(body);
}

function fillDocument(tool, card, done) {
  const path = String(tool.input.path);
  const name = path.split('/').pop();
  const content = String(tool.input.content ?? '');
  const size = tool.name === 'generate_pdf' ? 'PDF' : tr('v3.size.bytes', { n: new Blob([content]).size });
  card.classList.toggle('drafting', !done);
  const copy = h('button', 'copy-btn', escapeHtml(tr('v3.copy')));
  copy.type = 'button';
  copy.addEventListener('click', () => copyText(content, copy));
  const actions = [copy];
  const rel = done && workspacePath(path);
  if (rel) {
    // The card shows a PDF's Markdown source; the finished PDF opens in the viewer.
    const view = tool.name === 'generate_pdf' ? cedarViewer.viewButton(rel, { label: tr('v3.viewPdf') }) : null;
    if (view) actions.push(view);
    actions.push(downloadLink(rel, true));
  }
  const meta = done ? metaEl(size, tool.duration_ms) : spinnerMeta(tr('v3.beingWritten'));
  card.append(cardHead('doc', escapeHtml(name), { meta, actions }));
  const body = h('div', 'card-body');
  if (/\.txt$/i.test(path)) body.append(t('pre', 'plain', content));
  else {
    const md = markdownEl(content, keepStageAtEnd);
    if (tool.view) cedarTrust.sources.cite(md, tool.view.sources);
    body.append(md);
  }
  card.append(body);
  documentFilled(tool, actions, name);
}

function fillWidget(tool, card, done) {
  const w = WIDGETS[tool.name];
  const spec = done ? w.lib().parse(tool.output, tool.input) : null;
  const iconName = TOOLS[tool.name].icon;
  if (!done) { card.append(cardHead(iconName, toolHtml(tool, false), { meta: spinnerMeta(tr(w.waiting)) })); return; }
  // A file the widget can't draw is still a saved file.
  if (!spec && FILE_TOOLS.has(tool.name)) { fillFile(tool, card, done); return; }
  if (!spec) {
    // Not a usable result: fall back to the raw output, folded like a trace.
    card.classList.add('trace');
    card.append(cardHead(iconName, toolHtml(tool, true), { meta: metaEl('', tool.duration_ms), chevron: true }));
    const body = h('div', 'card-body');
    body.append(outputBlock(String(tool.output)));
    card.append(body);
    bindTrace(tool, card);
    return;
  }
  const key = `${tool.name}El`;
  tool[key] ??= w.lib().element(spec);
  // A widget that saved a file (a chart) keeps the file's View and Download buttons.
  const actions = [];
  const rel = FILE_TOOLS.has(tool.name) && workspacePath(String(tool.input?.path || ''));
  if (rel) {
    const view = cedarViewer.viewButton(rel);
    if (view) actions.push(view);
    actions.push(downloadLink(rel));
  }
  card.append(cardHead(iconName, toolHtml(tool, true), { meta: metaEl(w.count(spec), tool.duration_ms), actions }));
  const body = h('div', 'card-body');
  body.append(tool[key]);
  card.append(body);
}

function fillFile(tool, card, done) {
  const path = String(tool.input?.path || '');
  const actions = [];
  const rel = done && workspacePath(path);
  if (rel) {
    const view = cedarViewer.viewButton(rel);
    if (view) actions.push(view);
    actions.push(downloadLink(rel));
  }
  const meta = done ? metaEl(tr('v3.saved'), tool.duration_ms) : spinnerMeta(tr('v3.saving'));
  card.append(cardHead(TOOLS[tool.name].icon, toolHtml(tool, done), { meta, actions }));
}

function fillTrace(tool, card, done) {
  card.classList.add('trace');
  const input = tool.input || {};
  const spec = TOOLS[tool.name];
  const iconName = spec?.icon || 'tool';
  const err = done && tool.is_error;
  const body = h('div', 'card-body');
  let meta;
  if (!done) meta = spinnerMeta(tr('v3.running'));
  else if (err) meta = t('span', '', tr('v3.failed'));
  else meta = metaEl('', tool.duration_ms);
  let title = toolHtml(tool, done);

  switch (tool.name) {
    case 'web_search': {
      const results = done && !err ? parseSearchResults(tool.output) : [];
      if (results.length) {
        meta = metaEl(tr('v3.count.results', { count: results.length }), tool.duration_ms);
        const list = h('div', 'results');
        for (const r of results) {
          const item = h('div', 'result');
          item.append(h('div', 'head', linkHtml(r.url, r.title)));
          if (r.url) item.append(t('div', 'host', [hostOf(r.url), r.age].filter(Boolean).join(' · ')));
          if (r.snippet) item.append(t('div', 'snip', r.snippet));
          list.append(item);
        }
        body.append(list);
      } else if (done) body.append(outputBlock(String(tool.output).trim() || tr('v3.noResults')));
      break;
    }
    case 'bash': {
      const command = String(input.command || '');
      if (command.includes('\n')) body.append(outputBlock(command, tr('v3.label.command'), 'cmd'));
      if (done) body.append(outputBlock(String(tool.output).trim() || tr('v3.noOutput'), command.includes('\n') ? tr('v3.label.output') : ''));
      break;
    }
    case 'run_python': {
      body.append(outputBlock(String(input.code || ''), tr('v3.label.code'), 'cmd'));
      if (done) body.append(outputBlock(String(tool.output).trim() || tr('v3.noOutput'), tr('v3.label.output')));
      break;
    }
    case 'fetch_url':
      title = phraseHtml(done ? 'v3.tool.fetched' : 'v3.tool.fetching', linkHtml(String(input.url || '')));
      if (done) body.append(outputBlock(String(tool.output)));
      break;
    case 'read_file':
    case 'read_document':
    case 'ask_user':
      if (done) body.append(outputBlock(String(tool.output)));
      break;
    default:
      if (FILE_TOOLS.has(tool.name) || WIDGETS[tool.name]) {
        // A file or widget tool that failed: what it was asked and what came back.
        if (done) body.append(outputBlock(String(tool.output)));
      } else {
        // A tool this page doesn't know yet: still show what it was given and what it returned.
        if (!spec) title = done ? `<code>${escapeHtml(tool.name)}</code>` : phraseHtml('v3.tool.running', `<code>${escapeHtml(tool.name)}</code>`);
        body.append(outputBlock(JSON.stringify(input, null, 2), tr('v3.label.input'), 'cmd'));
        if (done) body.append(outputBlock(String(tool.output).trim() || tr('v3.noOutput'), tr('v3.label.output')));
      }
  }
  card.append(cardHead(iconName, title, { meta, chevron: true }));
  if (body.childNodes.length) card.append(body);
  bindTrace(tool, card);
}

/** A trace card opens and closes from its head (a link inside it still works as a link). */
function bindTrace(tool, card) {
  const head = card.querySelector('.card-head');
  head.setAttribute('role', 'button');
  head.setAttribute('aria-expanded', String(Boolean(tool.open)));
  head.tabIndex = 0;
  const toggle = () => { tool.open = !tool.open; card.classList.toggle('open', tool.open); head.setAttribute('aria-expanded', String(tool.open)); };
  head.addEventListener('click', (e) => { if (!e.target.closest('a, button')) toggle(); });
  head.addEventListener('keydown', (e) => { if (e.key === 'Enter' || e.key === ' ') { e.preventDefault(); toggle(); } });
}

/** The card of figures a response produced (its charts and pictures), after its other cards. */
function figuresCard(figures) {
  const card = h('article', 'card figures');
  const n = figures.filter((f) => f.classList?.contains('cedar-image')).length;
  card.append(cardHead('image', escapeHtml(tr('v3.count.images', { count: n })), { meta: t('span', '', tr('v3.fromResponse')) }));
  const body = h('div', 'card-body');
  body.append(...figures);
  card.append(body);
  return card;
}

// -- the conversation column -------------------------------------------------------------------

function note(cls, who, html, view) {
  const el = h('div', `note ${cls}`);
  if (who) el.append(h('div', 'who', who));
  const body = h('div', cls === 'cedar' ? 'md' : '', html);
  if (cls === 'cedar') cedarImages.hydrate(body, { onLoad: keepNotesAtEnd });
  if (cls === 'cedar' && view) cedarTrust.sources.cite(body, view.sources);
  el.append(body);
  return el;
}

function addTurn(turn) {
  const view = {
    turn, texts: [], textNotes: [], tools: [], images: [], byId: new Map(), usage: { input: 0, output: 0 },
    abort: new AbortController(), done: false,
    workingEl: null,
    stepsEl: null,  // the open run of step rows; a note from Cedar closes it
    plan: null, planEl: null,    // the plan Cedar committed to, if the server sends one
    approvals: new Map(),        // approval id -> card
    approvalsGranted: 0,
    reasoningEl: null,           // the open reasoning fold, closed by the next text
    sources: [],                 // what the turn read, numbered, for [n] citations
    started: null,               // run.started data (model, sandbox)
    startedAt: Date.now(),
  };
  state.views.set(turn.id, view);
  state.order.push(turn.id);
  view.workingEl = h('div', 'working');
  view.workingEl.append(h('span', 'spinner'), t('span', '', tr('v3.thinking')));
  startTurn(view, turn); // the layout shows the prompt and puts the working line where its notes will go
  if (ACTIVE.has(turn.status)) state.activeTurn = view;
  updateChrome();
  followEvents(view);
  return view;
}

/** After a picture in the conversation loads: stay at the end if the reader was there. */
function keepNotesAtEnd() {
  if (nearEnd(scrollers.notes)) scrollers.notes.scrollTop = scrollers.notes.scrollHeight;
}

/** What the turn is doing, for the header; the working line under the notes just says so, since
 *  the step row above it already names the tool. */
function setWorking(view, text) {
  view.doing = text;
  if (view.workingEl) view.workingEl.lastChild.textContent = text === tr('v3.thinking') ? tr('v3.thinking') : tr('v3.working');
}

function fillStep(tool) {
  const row = tool.step;
  if (!row) return;
  const done = tool.output !== undefined;
  row.className = `step ${!done ? 'running' : tool.is_error ? 'err' : 'done'}`;
  row.querySelector('.what').innerHTML = toolHtml(tool, done);
  const ms = row.querySelector('.ms');
  ms.textContent = !done ? '…' : tool.is_error ? tr('v3.failed') : fmtMs(tool.duration_ms);
  ms.classList.toggle('dbg', done && !tool.is_error); // how long a step took is for expert mode
  const where = cardKind(tool) === 'none' ? '' : ` · ${tr('v3.clickToSee')}`;
  row.title = toolText(tool, done) + where;
  stepFilled(tool);
}

// -- the plan, approvals, reasoning and sources ------------------------------------------------

/** The sources a turn has read so far, numbered in the order it read them. */
const sourcesOf = (view) => cedarTrust.sources.collect(view.tools, parseSearchResults);

async function approvePlan(view, steps) {
  try {
    await api('POST', `/turns/${view.turn.id}/plan`, { steps });
  } catch (e) { toast(e.message); throw e; }
  showPlan(view, { steps }, false);
  planChanged(view);
  setWorking(view, tr('v3.thinking'));
}

/** A risky call waits on the reader: the card with Allow once / Always / Skip. */
function showApproval(view, d, at) {
  const spec = { id: d.id, tool: d.tool, input: d.input || {}, reason: d.reason, scope: d.scope, rule: d.rule, always: d.always, server: d.server };
  // A guide turn asks once, to look at the screen: said in the reader's language.
  if (cedarGuide.asks(view.started, spec)) Object.assign(spec, cedarGuide.asking(view.started), { always: false });
  const el = cedarTrust.approval.element(spec, {
    onDecide: async (decision) => {
      // A guide turn's one question: Cedar's window steps aside before the screen is looked at.
      if (decision !== 'deny' && cedarGuide.asks(view.started, spec)) await cedarGuide.allowing(view.started);
      try { await api('POST', `/turns/${view.turn.id}/approvals/${encodeURIComponent(spec.id)}`, { decision }); }
      catch (e) { toast(e.message); throw e; }
      if (decision !== 'deny') view.approvalsGranted++;
      setWorking(view, tr('v3.thinking'));
    },
  });
  view.approvals.set(String(d.id), el);
  placeNote(view, el, at);
  view.stepsEl = null;
  setWorking(view, tr('v3.waitingOk'));
}

/** Cedar's reasoning, folded; text for the same stretch of thinking is appended to one fold. */
function showReasoning(view, d, at) {
  if (!view.reasoningEl) {
    view.reasoningEl = cedarTrust.reasoning.element(d.text || '', d.duration_ms);
    placeNote(view, view.reasoningEl, at);
    view.stepsEl = null;
  } else {
    view.reasoningEl.cedarReasoning.append(d.text || '');
    if (typeof d.duration_ms === 'number') view.reasoningEl.cedarReasoning.done(d.duration_ms);
  }
  if (d.done) view.reasoningEl = null;
}

// -- events ------------------------------------------------------------------------------------

function parseSse(raw) {
  let data = '';
  for (const line of raw.split('\n')) if (line.startsWith('data:')) data += line.slice(line[5] === ' ' ? 6 : 5);
  if (!data) return null;
  try { return JSON.parse(data); } catch { return null; }
}

async function followEvents(view) {
  let after = 0;
  let failures = 0;
  while (!view.done) {
    try {
      const res = await fetch(`/api/turns/${view.turn.id}/events?after=${after}`, { headers: authHeaders(), signal: view.abort.signal });
      if (res.status === 401) { await askToken(true); continue; }
      if (!res.ok) {
        const data = await res.json().catch(() => null);
        const err = new Error(data?.error?.message || tr('v3.loadResponseFailed', { status: String(res.status) }));
        err.fatal = res.status < 500;
        throw err;
      }
      const reader = res.body.getReader();
      const decoder = new TextDecoder();
      let buf = '';
      for (;;) {
        const { value, done } = await reader.read();
        if (done) break;
        buf += decoder.decode(value, { stream: true });
        let cut;
        while ((cut = buf.indexOf('\n\n')) >= 0) {
          const event = parseSse(buf.slice(0, cut));
          buf = buf.slice(cut + 2);
          if (!event) continue;
          after = event.seq;
          failures = 0;
          applyEvent(view, event);
        }
      }
    } catch (e) {
      if (view.abort.signal.aborted) return;
      console.error('while following the response', e?.stack || e?.message || e);
      if (e.fatal || ++failures > 5) { finishTurn(view, { type: 'run.failed', data: { error: e.message } }); return; }
    }
    if (!view.done) await sleep(Math.min(1000 * 2 ** failures, 8000));
  }
}

function applyEvent(view, event) {
  const d = event.data || {};
  switch (event.type) {
    case 'run.started':
      view.started = d;
      view.startedAt = new Date(event.created_at || Date.now()).getTime();
      return;
    case 'plan':
      showPlan(view, { ...d, created_at: event.created_at }, d.awaiting !== false);
      break;
    case 'plan.updated':
      showPlan(view, { ...d, created_at: event.created_at }, false);
      break;
    case 'assistant.reasoning':
      showReasoning(view, d, event.created_at);
      break;
    case 'approval.required':
      showApproval(view, d, event.created_at);
      break;
    case 'approval.resolved': {
      const el = view.approvals.get(String(d.id));
      if (el && el.dataset.state === 'pending') {
        cedarTrust.approval.settle(el, d.decision, event.created_at);
        if (d.decision !== 'deny' && d.decision !== 'timeout') view.approvalsGranted++;
      }
      setWorking(view, tr('v3.thinking'));
      break;
    }
    case 'guide.step':
      placeNote(view, cedarGuide.step(view.turn, d), event.created_at);
      view.stepsEl = null;
      setWorking(view, tr('guide.waiting'));
      break;
    case 'guide.answered':
      cedarGuide.answered(view.turn, d);
      setWorking(view, tr('v3.thinking'));
      break;
    case 'assistant.text': {
      view.texts.push(d.text);
      view.reasoningEl = null;
      view.sources = sourcesOf(view);
      const n = note('cedar', 'Cedar', renderMarkdown(d.text), view);
      view.textNotes.push(n);
      placeNote(view, n, event.created_at);
      view.stepsEl = null; // the next tool call starts a new run of steps, after this note
      setWorking(view, tr('v3.thinking'));
      break;
    }
    case 'tool.call': {
      const tool = { id: d.id, name: d.name, input: d.input || {}, open: false, view, stepId: d.step ?? null };
      view.tools.push(tool);
      view.reasoningEl = null;
      if (tool.stepId != null) view.planEl?.cedarPlan.mark(tool.stepId, 'running');
      view.byId.set(d.id, tool);
      addStep(view, tool);
      const card = cardFor(tool);
      if (!card.hidden) placeCard(view, card);
      setWorking(view, toolText(tool, false));
      break;
    }
    case 'tool.result': {
      const tool = view.byId.get(d.id);
      if (tool) {
        Object.assign(tool, { output: String(d.output ?? ''), is_error: Boolean(d.is_error), duration_ms: d.duration_ms, sources: d.sources });
        if (tool.is_error) tool.open = true; // a failure is worth reading
        fillStep(tool);
        if (tool.name === 'computer') cedarGuide.acted(view.turn);
        if (tool.stepId != null) view.planEl?.cedarPlan.mark(tool.stepId, tool.is_error ? 'error' : 'done');
        view.sources = sourcesOf(view); // before the card is filled: a document cites them
        const wasHidden = tool.card.hidden;
        const follow = nearEnd(scrollers.cards, 240) || view === state.activeTurn;
        fillCard(tool);
        if (wasHidden && !tool.card.hidden) placeCard(view, tool.card);
        else if (follow && !tool.card.hidden) scrollers.cards.scrollTop = scrollers.cards.scrollHeight;
        renderSources(view);
        // Questions for the user are a form in the conversation, closed if a later message answered them.
        const spec = tool.name === 'ask_user' && !tool.is_error && cedarClarify.parse(tool.output);
        if (spec) {
          const answered = state.order[state.order.length - 1] !== view.turn.id;
          const n = note('clarify', escapeHtml(tr('v3.cedarAsks')), '');
          n.lastChild.append(cedarClarify.element(spec, { answered, onSubmit: (text) => answerQuestions(text, view.started) }));
          placeNote(view, n, event.created_at);
          view.stepsEl = null;
        }
        // A suggested follow-up is a card with the buttons that decide about it.
        const followUp = tool.name === 'suggest_follow_up' && !tool.is_error && cedarFollowUp.parse(tool.output);
        if (followUp) placeDecision(view, cedarFollowUp.element(followUp, { turnId: view.turn.id, callId: tool.id }), tr('followup.suggests'));
        // Something Cedar could not do offers to be sent as feedback; a call held for approval
        // instead of made shows what would go out, with the buttons that decide about it.
        const limitation = tool.name === 'report_limitation' && !tool.is_error && cedarHandover.limitation.parse(tool.output);
        const held = !limitation && !tool.is_error && cedarHandover.held.parse(tool.output);
        if (limitation || held) {
          const card = limitation ? cedarHandover.limitation.element(limitation, { turnId: view.turn.id, callId: tool.id }) : cedarHandover.held.element(held);
          // What Cedar couldn't do is brought into view once the reply is written (see closeTurn).
          placeDecision(view, card, tr(limitation ? 'handover.limitation.heading' : 'handover.held.heading'), Boolean(limitation));
        }
        // The images a call produced are shown once each, after the reply: see finishTurn.
        // A chart drawn as a card isn't shown again.
        if (!tool.is_error && !(tool.name === 'generate_chart' && cedarChart.parse(tool.output, tool.input))) {
          for (const path of cedarImages.produced(tool.name, tool.input, tool.output)) {
            if (!view.images.includes(path)) view.images.push(path);
          }
        }
      }
      setWorking(view, tr('v3.thinking'));
      break;
    }
    case 'usage':
      view.usage.input += d.input_tokens || 0;
      view.usage.output += d.output_tokens || 0;
      if (typeof d.cost_usd === 'number') view.usage.cost_usd = (view.usage.cost_usd || 0) + d.cost_usd;
      updateChrome();
      return;
    default:
      if (TERMINAL.has(event.type)) { finishTurn(view, event); return; }
      return;
  }
  updateChrome();
}

/** Shown when the server stopped the reply at its output limit (`stop_reason: max_tokens`). */
const CUT_OFF = () => tr('v3.cutOff');

function finishTurn(view, event) {
  if (view.done) return;
  view.done = true;
  // The working line marks where this turn's notes end, so they land there even when a later turn's
  // notes are already in the column (a conversation's turns are replayed side by side).
  const anchor = view.workingEl;
  view.workingEl = null;
  view.endedAt = new Date(event.created_at || Date.now()).getTime();
  const put = (node) => putClosing(view, node, anchor, event.created_at);
  const d = event.data || {};
  // Pictures the reply itself places, in its notes or in the document it wrote, are not shown again.
  const shown = new Set([...view.textNotes, view.group].flatMap((n) => [...cedarImages.shown(n)]));
  const figures = cedarImages.figuresFor(view.images, { skip: shown, onLoad: keepStageAtEnd });
  if (figures.length) placeCard(view, figuresCard(figures));
  if (event.type === 'run.failed') {
    const n = note('error', '');
    n.lastChild.textContent = d.error || tr('v3.somethingWrong');
    put(n);
  } else if (event.type === 'run.cancelled') {
    put(note('muted', '', escapeHtml(d.reason === 'server shutting down' ? tr('v3.stoppedShutdown') : tr('v3.stopped'))));
  } else if (d.stop_reason === 'max_tokens') {
    put(note('error', '', escapeHtml(CUT_OFF())));
  } else if (!view.texts.length && d.stop_reason !== 'ask_user') {
    put(note('muted', '', escapeHtml(tr('v3.noText'))));
  }
  for (const tool of view.tools) {
    if (tool.output === undefined) { Object.assign(tool, { output: '', is_error: true }); fillStep(tool); fillCard(tool); }
  }
  if (event.type === 'run.completed') cedarReadAloud.attach(view.textNotes[view.textNotes.length - 1]);
  const saveGuide = cedarGuide.finished(view.turn, event.type);
  if (saveGuide) put(saveGuide);
  closeTurn(view, event, anchor, put);
  if (state.activeTurn === view) {
    state.activeTurn = null;
    // Watched to the end: not news. Hidden tabs leave it unread, for the inbox and the title.
    markSeen();
    restOnResult(view);
  }
  view.lastEvent = event.type;
  updateChrome();
  renderRecents();
  if (els.filesDialog.open) loadFiles(); // the response may have added or changed files
}

// -- chrome ------------------------------------------------------------------------------------

/** Whether the open conversation has a finished response to make an agent from. */
function hasCompletedTurn() {
  for (const view of state.views.values()) {
    if (view.lastEvent === 'run.completed' || (!view.lastEvent && view.turn.status === 'completed')) return true;
  }
  return false;
}

/** New leads to the start page, so on the start page itself it has nothing to do: shown only
 *  with a conversation open, or over the Agents, Actions or What Cedar knows page. */
function syncNewChat() {
  els.newChat.hidden = els.newChatDivider.hidden = !state.current && !state.onPage;
}

function updateChrome() {
  const c = state.current;
  const busy = Boolean(state.activeTurn);
  const latest = state.views.get(state.order[state.order.length - 1]);
  els.app.classList.toggle('empty', !c);
  els.title.textContent = c ? (c.title || tr('v3.newChat')) : '';
  els.deleteChat.hidden = !c;
  els.renameItem.hidden = !c;
  els.filesBtn.hidden = !c;
  syncNewChat();
  cedarAgents.badge(els.agentBadge, c, c?.agent);
  cedarStar.setCurrent(c);
  cedarPrivate.setCurrent(c);
  els.agentBtn.hidden = Boolean(!c || c.schedule_id || busy || state.sending || !hasCompletedTurn());
  els.stop.hidden = !busy;
  els.when.textContent = c?.created_at ? new Date(c.created_at).toLocaleDateString(cedarI18n.locale, { weekday: 'long', day: 'numeric', month: 'long' }) : '';
  els.status.className = 'status' + (busy ? ' live' : latest?.lastEvent === 'run.failed' ? ' error' : '');
  const doing = state.activeTurn?.doing || tr('v3.thinking');
  els.statusText.textContent = busy ? tr('v3.status.working', { doing: `${doing[0].toLocaleLowerCase(cedarI18n.locale)}${doing.slice(1)}` })
    : latest?.lastEvent === 'run.failed' ? tr('v3.status.failed') : '';
  els.send.disabled = state.sending || busy || state.noModels || !els.input.value.trim();
  // On the home screen, with nothing typed yet, the message box shows example tasks being typed.
  if (!typewriter.sync(!c && !busy && !state.noModels && !els.input.value)) {
    els.input.placeholder = state.noModels ? NO_MODELS()
      : busy ? tr('v3.placeholder.busy') : tr(layout.key(c ? 'placeholder.reply' : 'placeholder.new'));
  }
  const total = { input: 0, output: 0 };
  for (const view of state.views.values()) {
    total.input += view.usage.input; total.output += view.usage.output;
    if (typeof view.usage.cost_usd === 'number') total.cost_usd = (total.cost_usd || 0) + view.usage.cost_usd;
  }
  chromeChanged(c, total);
  // A private chat's title stays out of the tab and the browser's history.
  cedarNotify.setTitle(c?.private ? `${tr('private.title')} – Cedar` : c?.title ? `${c.title} – Cedar` : 'Cedar');
}

/** The open conversation has been looked at: nothing in it is unread any more. */
function markSeen() {
  const c = state.current;
  if (!c || document.visibilityState !== 'visible') return;
  c.unread = false;
  const listed = state.conversations.find((x) => x.id === c.id);
  if (listed) listed.unread = false;
  cedarNotify.seen(c.id);
}

// -- the conversations list ---------------------------------------------------------------------
// (Opening and closing it is the layout's: a drawer in Ledger, a sidebar in Dossier.)

function renderRecents() {
  conversationsChanged();
  els.recents.textContent = '';
  if (!state.conversations.length) { els.recents.append(t('div', 'empty-list', tr('v3.noConversations'))); return; }
  for (const c of state.conversations) {
    const a = h('a', 'conv');
    a.href = `#/c/${c.id}`;
    if (state.current?.id === c.id) a.classList.add('active');
    a.append(t('span', 'name', c.title || tr('v3.newChat')));
    a.title = c.title || tr('v3.newChat');
    a.classList.toggle('is-unread', Boolean(c.unread));
    if (state.current?.id === c.id && state.activeTurn) a.append(h('span', 'live'));
    else if (c.needs_answer) a.append(t('span', 'needs', tr('v3.needsAnswer')));
    else if (c.unread) a.append(h('span', 'unread'));
    const del = h('button', 'del', '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M4 7h16M9 7V4h6v3M6 7l1 13h10l1-13"/></svg>');
    del.type = 'button';
    del.setAttribute('aria-label', tr('v3.deleteNamed', { title: c.title || tr('v3.newChat') }));
    del.addEventListener('click', (e) => { e.preventDefault(); e.stopPropagation(); deleteConversation(c); });
    a.append(del);
    els.recents.append(a);
  }
}

async function loadConversations() {
  try { state.conversations = (await api('GET', '/conversations')).conversations; } catch (e) { toast(e.message); }
  renderRecents();
}

function resetView() {
  for (const view of state.views.values()) view.abort.abort();
  state.views.clear();
  state.order = [];
  state.activeTurn = null;
  state.unseen = 0;
  clearTurns();
  if (els.filesDialog.open) els.filesDialog.close();
}

function showNewChat() {
  state.loadToken++;
  resetView();
  state.current = null;
  cedarSettings.conversationChanged();
  cedarAttach.clear();
  updateChrome();
  renderRecents();
  els.input.focus();
}

async function openConversation(id) {
  const token = ++state.loadToken;
  resetView();
  let detail;
  try { detail = await api('GET', `/conversations/${id}`); } catch (e) {
    if (token !== state.loadToken) return;
    toast(e.message);
    location.hash = '#/';
    return;
  }
  if (token !== state.loadToken) return;
  state.current = detail.conversation;
  // The agent whose run this is, if it is one: the badge in the header links to it.
  state.current.agent = detail.agent;
  // What was already decided about the follow-ups suggested in it: their cards say so.
  cedarFollowUp.known(detail.followups);
  cedarHandover.known(detail.limitations);
  cedarSettings.conversationChanged();
  cedarAttach.clear();
  restorePickers(detail.conversation);
  for (const turn of detail.turns) addTurn(turn);
  updateChrome();
  renderRecents();
  if (narrow.matches) setPane('talk');
  els.input.focus();
  markSeen();
}

// -- the model and reasoning pickers -----------------------------------------------------------

/** Load cedar's registry into the pickers. Without a model registered, sending is off. */
async function loadModels() {
  try { await cedarModels.load(api); } catch { return; } // cedar unreachable: leave the pickers as they are
  state.noModels = !cedarModels.all().length;
  const model = cedarModels.byId(els.model.value) ? els.model.value : '';
  cedarModels.fillSelect(els.model, { selected: model });
  cedarModels.fillLevels(els.reasoning, els.model.value, els.reasoning.value);
  syncAttach();
  sendMenu?.refresh();
  updateChrome();
}

/** The paperclip takes PDFs for any model, and images while the chosen one (or the default) does. */
function syncAttach() {
  cedarAttach.setImages(cedarModels.multimodal(els.model.value));
}

/** Put the conversation's last model and reasoning level back into the pickers. */
function restorePickers(conversation) {
  if (!cedarModels.loaded()) return;
  const model = cedarModels.byId(conversation.model) ? conversation.model : '';
  cedarModels.fillSelect(els.model, { selected: model });
  cedarModels.fillLevels(els.reasoning, model, conversation.reasoning || '');
  syncAttach();
  sendMenu?.refresh();
}

cedarModels.bindPair(els.model, els.reasoning);
els.model.addEventListener('change', syncAttach);
// The send button's menu: shows the chosen model and level, and changes them.
let sendMenu = null;
document.addEventListener('cedar-models-changed', loadModels);

function route() {
  closeDrawer();
  // The Agents page has the hash to itself (agents.js); everything else is a conversation.
  // (So have the Actions page, actions.js, and What Cedar knows, knows.js; all are asked, so each
  // can close when it isn't its turn.)
  state.onPage = [cedarAgents.route(), cedarActions.route(), cedarKnows.route()].some(Boolean);
  syncNewChat();
  if (state.onPage) return;
  const m = location.hash.match(/^#\/c\/([0-9a-f-]{36})$/i);
  if (m) { if (state.current?.id !== m[1]) openConversation(m[1]); } else showNewChat();
}

// -- files -------------------------------------------------------------------------------------

/** API path (without the `/api` prefix) of the conversation's file listing, or of one file. */
function filesPath(path) {
  const base = `/conversations/${state.current.id}/files`;
  return path ? `${base}/${path.split('/').map(encodeURIComponent).join('/')}` : base;
}

function formatSize(n) {
  const num = (x, digits) => cedarI18n.number(x, { minimumFractionDigits: digits, maximumFractionDigits: digits, useGrouping: false });
  if (n < 1024) return tr('v3.size.bytes', { n });
  if (n < 1024 * 1024) return tr('v3.size.kb', { n: num(n / 1024, n < 10 * 1024 ? 1 : 0) });
  return tr('v3.size.mb', { n: num(n / (1024 * 1024), 1) });
}

function renderFiles(listing) {
  els.filesList.textContent = '';
  if (!listing.files.length) {
    els.filesList.append(t('div', 'empty-list', tr('v3.noFiles')));
    return;
  }
  for (const f of listing.files) {
    const row = h('div', 'file-row');
    const path = h('span', 'path');
    const bdi = document.createElement('bdi');
    bdi.textContent = f.path;
    path.title = f.path;
    path.append(bdi);
    const size = h('span', 'size');
    size.textContent = formatSize(f.size);
    const view = cedarViewer.viewButton(f.path);
    row.append(path, size);
    if (view) row.append(view);
    row.append(downloadLink(f.path));
    els.filesList.append(row);
  }
  if (listing.truncated) els.filesList.append(t('div', 'empty-list', tr('v3.filesTruncated', { count: 1000 })));
}

async function loadFiles() {
  if (!state.current) return;
  const id = state.current.id;
  els.filesList.textContent = '';
  els.filesList.append(t('div', 'empty-list', tr('v3.loading')));
  try {
    const listing = await api('GET', filesPath());
    if (state.current?.id !== id || !els.filesDialog.open) return;
    renderFiles(listing);
  } catch (e) {
    if (state.current?.id !== id) return;
    els.filesList.textContent = '';
    const note = h('div', 'empty-list');
    note.textContent = e.message;
    els.filesList.append(note);
  }
}

function openFiles() {
  if (!state.current) return;
  els.filesDialog.showModal();
  loadFiles();
}

/** Fetch a workspace file with the access token. Returns the ok response, or throws. */
async function fetchWorkspaceFile(path) {
  if (!state.current) throw new Error(tr('v3.noConversationOpen'));
  let res = await fetch(`/api${filesPath(path)}`, { headers: authHeaders() });
  if (res.status === 401) { await askToken(true); res = await fetch(`/api${filesPath(path)}`, { headers: authHeaders() }); }
  if (!res.ok) { const data = await res.json().catch(() => null); throw new Error(data?.error?.message || tr('v3.fetchFileFailed', { status: String(res.status) })); }
  return res;
}

/** Download a workspace file. The button is busy while the file is fetched. A browser shows the
 *  download in its own list, and the page says it happened; the desktop app saves it to the
 *  Downloads folder without a word, so the page waits for the app to say where it went (see
 *  cedarDownloaded). */
async function downloadFile(path, button) {
  if (!state.current) return;
  const name = path.split('/').pop();
  if (button) { button.disabled = true; button.setAttribute('aria-busy', 'true'); }
  try {
    const res = await fetchWorkspaceFile(path);
    const blob = await res.blob();
    const url = URL.createObjectURL(blob);
    const a = document.createElement('a');
    a.href = url;
    a.download = name;
    document.body.append(a);
    a.click();
    a.remove();
    setTimeout(() => URL.revokeObjectURL(url), 60_000);
    if (window.__CEDAR_DESKTOP_APP__ !== true) toast(tr('files.downloaded', { name }));
  } catch (e) { toast(e.message); } finally { if (button) { button.disabled = false; button.removeAttribute('aria-busy'); } }
}

/** The desktop app's word that a download finished (desktop/src/window.rs): `{ name, folder, ok }`,
 *  the name it was saved under (it adds " (1)" when the name is taken) and the folder's name. */
function cedarDownloaded(download) {
  const name = String(download?.name || '');
  if (!name) return;
  toast(download.ok ? tr('files.savedIn', { name, folder: String(download.folder || '') }) : tr('files.saveFailed', { name }));
}

// -- composer, rename, delete ------------------------------------------------------------------

/** The home screen's example tasks, typed into the empty message box's placeholder one after
 *  another, then erased. sync(on) starts or stops it and says whether it is running; prompt() is
 *  the full task behind the example on show, which Tab puts in the box. With reduced motion the
 *  examples are swapped whole instead of typed. */
const typewriter = (() => {
  const EXAMPLES = [
    ['v3.example1.text', 'v3.example1.prompt'],
    ['v3.example2.text', 'v3.example2.prompt'],
    ['v3.example3.text', 'v3.example3.prompt'],
  ];
  const TYPE = 38, ERASE = 16, HOLD = 2400, GAP = 450, STILL = 4200;
  const reduced = window.matchMedia('(prefers-reduced-motion: reduce)');
  let running = false, timer = 0, index = 0, length = 0, erasing = false;

  function step() {
    const text = tr(EXAMPLES[index][0]);
    if (reduced.matches) {
      els.input.placeholder = text;
      index = (index + 1) % EXAMPLES.length;
      timer = setTimeout(() => { step(); }, STILL);
      return;
    }
    let wait;
    if (!erasing) {
      length = Math.min(length + 1, text.length);
      if (length === text.length) { erasing = true; wait = HOLD; } else wait = TYPE;
    } else {
      length = Math.max(length - 1, 0);
      if (!length) { erasing = false; index = (index + 1) % EXAMPLES.length; wait = GAP; } else wait = ERASE;
    }
    els.input.placeholder = text.slice(0, length);
    timer = setTimeout(step, wait);
  }

  function sync(on) {
    if (on === running) return running;
    running = on;
    clearTimeout(timer);
    if (on) { length = 0; erasing = false; step(); }
    return running;
  }

  function prompt() {
    if (!running) return '';
    // With reduced motion `index` has already moved on to the next one.
    const shown = reduced.matches ? (index + EXAMPLES.length - 1) % EXAMPLES.length : index;
    return tr(EXAMPLES[shown][1]);
  }

  return { sync, prompt };
})();

function autosize() {
  els.input.style.height = 'auto';
  els.input.style.height = `${Math.min(els.input.scrollHeight, window.innerHeight * 0.4)}px`;
  // The box's text changed without an input event (sent, an example, a first task): colour its
  // skill commands again.
  if (typeof cedarSkills !== 'undefined') cedarSkills.paint(els.input);
}

/** Send the answers from a question form; throws if they could not be sent, so the form stays open. */
async function answerQuestions(text, asked) {
  if (state.activeTurn || state.sending) {
    toast(tr('v3.waitBeforeAnswering'));
    throw new Error('busy');
  }
  if (!(await sendMessage(text, asked))) throw new Error('not sent');
}

/**
 * Send the message box's text, or `answer` (from a question form) with the box left as it is;
 * `asked` is then the `run.started` of the turn that asked. Resolves to whether the message was sent.
 */
async function sendMessage(answer, asked) {
  const typed = typeof answer !== 'string';
  // Still dictating: the message is what was said up to now, once it is written down (voice.js),
  // and it goes to the conversation it was dictated in or nowhere.
  if (typed && !state.sending && !state.activeTurn) {
    const here = state.loadToken;
    if (!(await cedarVoice.settle()) || here !== state.loadToken) return false;
  }
  const content = (typed ? els.input.value : answer).trim();
  if (!content || state.sending || state.activeTurn) return false;
  // Only skill commands, nothing asked: say so and keep the text (skills.js).
  const needsTask = typed ? cedarSkills.needsTask(content) : '';
  if (needsTask) { toast(needsTask); els.input.focus(); return false; }
  state.sending = true;
  updateChrome();
  const token = state.loadToken;
  try {
    let conversation = state.current;
    if (!conversation) {
      // A private chat (private.js) is in no list, here as on the server.
      conversation = await api('POST', '/conversations', cedarPrivate.wanted() ? { private: true } : {});
      state.current = conversation;
      if (!conversation.private) state.conversations.unshift(conversation);
      await cedarSettings.beforeSend(conversation);
      history.pushState(null, '', `#/c/${conversation.id}`);
    }
    const body = { content, locale: cedarI18n.locale, timezone: (() => { try { return Intl.DateTimeFormat().resolvedOptions().timeZone || undefined; } catch { return undefined; } })() };
    if (els.model.value) body.model = els.model.value;
    if (els.reasoning.value) body.reasoning = els.reasoning.value;
    const attachments = typed ? cedarAttach.payload() : [];
    if (attachments.length) body.attachments = attachments;
    // `/name` words anywhere in the text invoke skills (skills.js); the text is sent as typed.
    const skills = typed ? cedarSkills.invoked(content) : [];
    if (skills.length) body.skills = skills;
    // "Show me how" (guide.js): Cedar shows each step on the screen, and the person does it.
    // An answer to a question asked in such a turn goes on the same way, on the same display.
    const onScreen = typed ? (cedarGuide.wanted() && { how: cedarGuide.wanted(), display: cedarGuide.display() }) : cedarGuide.goesOn(asked);
    if (onScreen) {
      // Shown how ("guide"), or done while the person watches ("operate").
      body[onScreen.how] = true;
      // On the display the person chose, when there is more than one.
      if (onScreen.display != null) body.guide_display = onScreen.display;
    }
    const turn = await api('POST', `/conversations/${conversation.id}/messages`, body);
    if (typed) {
      els.input.value = '';
      cedarAttach.clear(); // only once sent: a failed send keeps the files, like the text
      autosize();
    }
    if (token !== state.loadToken) return true;
    if (!conversation.title) conversation.title = turn.prompt.split('\n').find((l) => l.trim())?.trim().slice(0, 60);
    if (!conversation.private) state.conversations = [conversation, ...state.conversations.filter((c) => c.id !== conversation.id)];
    addTurn(turn);
    renderRecents();
    loadConversations();
    return true;
  } catch (e) {
    toast(e.message);
    return false;
  } finally {
    state.sending = false;
    updateChrome();
  }
}

async function stopActive() {
  const view = state.activeTurn;
  if (!view) return;
  els.stop.disabled = true;
  try { await api('POST', `/turns/${view.turn.id}/cancel`); } catch (e) { toast(e.message); }
  els.stop.disabled = false;
}

async function deleteConversation(c) {
  if (!(await cedarConfirm(tr('v3.deleteConfirm', { title: c.title || tr('v3.newChat') }), { ok: tr('v3.delete') }))) return;
  try { await api('DELETE', `/conversations/${c.id}`); } catch (e) { toast(e.message); return; }
  state.conversations = state.conversations.filter((x) => x.id !== c.id);
  if (state.current?.id === c.id) location.hash = '#/';
  renderRecents();
}

function startRename() {
  if (!state.current) return;
  els.title.hidden = true;
  els.titleInput.hidden = false;
  els.titleInput.value = state.current.title || '';
  els.titleInput.focus();
  els.titleInput.select();
}

async function finishRename(save) {
  if (els.titleInput.hidden) return;
  const title = els.titleInput.value.trim();
  els.titleInput.hidden = true;
  els.title.hidden = false;
  const c = state.current;
  if (!save || !c || !title || title === c.title) return;
  try {
    const updated = await api('PATCH', `/conversations/${c.id}`, { title });
    c.title = updated.title;
    const listed = state.conversations.find((x) => x.id === c.id);
    if (listed) listed.title = updated.title;
    updateChrome();
    renderRecents();
  } catch (e) { toast(e.message); }
}

// -- the More menu ---------------------------------------------------------------------------
// Rename, the run's details and Delete live in the More menu (more-menu.js opens and closes it);
// Settings is its own button in the top bar, on the home screen and in a conversation alike.

els.renameItem.addEventListener('click', startRename);

// -- wiring ------------------------------------------------------------------------------------

els.composer.addEventListener('submit', (e) => { e.preventDefault(); sendMessage(); });
els.input.addEventListener('input', () => { autosize(); updateChrome(); });
els.input.addEventListener('keydown', (e) => {
  // Tab takes the example task being shown into the message box, in full.
  const example = e.key === 'Tab' && !e.shiftKey && !els.input.value && typewriter.prompt();
  if (example) { e.preventDefault(); els.input.value = example; autosize(); updateChrome(); return; }
  if (e.key === 'Enter' && !e.shiftKey && !e.isComposing) { e.preventDefault(); sendMessage(); }
});
els.stop.addEventListener('click', stopActive);
els.newChat.addEventListener('click', () => { location.hash = '#/'; if (!state.current) els.input.focus(); });
els.deleteChat.addEventListener('click', () => state.current && deleteConversation(state.current));
els.filesBtn.addEventListener('click', openFiles);
els.agentBtn.addEventListener('click', () => state.current && cedarAgents.newFrom(state.current, { model: els.model.value, reasoning: els.reasoning.value }));
$('files-refresh').addEventListener('click', loadFiles);
$('files-close').addEventListener('click', () => els.filesDialog.close());
els.chatsBtn.addEventListener('click', () => (drawerOpen() ? closeDrawer() : openDrawer()));
// "New private chat" in the conversations drawer.
document.addEventListener('click', (e) => {
  if (!e.target.closest('[data-private-new]')) return;
  cedarPrivate.want(true);
  closeDrawer();
  if (location.hash && location.hash !== '#/') location.hash = '#/';
  els.input.focus();
});
{
  const hour = new Date().getHours();
  const greeting = tr(layout.key(hour < 12 ? 'greeting.morning' : hour < 18 ? 'greeting.afternoon' : 'greeting.evening'));
  // "Good morning." on its own line, the question under it.
  const cut = greeting.search(/[.!。]\s/);
  els.greeting.textContent = cut < 0 ? greeting : greeting.slice(0, cut + 1);
  if (cut >= 0) els.greeting.append(document.createElement('br'), greeting.slice(cut + 1).trim());
}
els.setupResume.addEventListener('click', () => cedarSetup.open());
els.drawerClose.addEventListener('click', closeDrawer);
els.backdrop.addEventListener('click', closeDrawer);
$('drawer-new').addEventListener('click', () => { closeDrawer(); if (!state.current) els.input.focus(); });
els.title.addEventListener('click', startRename);
els.titleInput.addEventListener('keydown', (e) => { if (e.key === 'Enter') finishRename(true); if (e.key === 'Escape') finishRename(false); });
els.titleInput.addEventListener('blur', () => finishRename(true));
document.addEventListener('click', (e) => {
  const button = e.target.closest('[data-copy-code]');
  if (button) copyText(button.closest('.code').querySelector('code').textContent, button);
});
window.addEventListener('hashchange', route);
document.addEventListener('keydown', (e) => {
  if ((e.metaKey || e.ctrlKey) && e.shiftKey && e.key.toLowerCase() === 'o') { e.preventDefault(); location.hash = '#/'; }
  if (e.key === 'Escape' && drawerOpen()) { closeDrawer(); els.chatsBtn.focus(); }
});
narrow.addEventListener('change', narrowChanged);

async function init() {
  cedarImages.init({ fetchFile: fetchWorkspaceFile, open: cedarViewer.open, download: downloadFile });
  cedarViewer.init({ fetchFile: fetchWorkspaceFile, renderMarkdown, download: downloadFile });
  cedarAgents.init({ api, toast, renderMarkdown });
  cedarActions.init({ api, toast });
  cedarFollowUp.init({ api, toast });
  cedarStar.init({ api, toast, onOpen: closeDrawer });
  cedarSearch.init({ api, onOpen: closeDrawer, reveal: openDrawer });
  cedarSettings.init({
    api, toast, authHeaders,
    config: () => state.config,
    current: () => state.current,
    anchor: els.reasoning,
  });
  cedarContrib.init({ api, toast, config: () => state.config, current: () => state.current });
  // The paperclip goes after the Tools button that settings.js puts after the model picker; the
  // row of chosen files sits above the message box.
  cedarAttach.init({
    form: els.composer,
    textarea: els.input,
    anchor: els.reasoning,
    before: els.input,
    toast,
  });
  // The microphone sits beside the send button, once voice input is on (Settings -> Voice).
  cedarVoice.init({ api, toast, authHeaders, textarea: els.input, before: els.send });
  cedarPictures.init({ toast, authHeaders });
  // Read aloud under an answer, once text to speech is on (Settings -> Voice).
  cedarReadAloud.init({ toast, authHeaders });
  cedarTts.init({ toast, authHeaders });
  // Settings -> Skills, and the slash menu of the message box (typing / lists the skills).
  cedarSkills.init({ api, toast, authHeaders, textarea: els.input });
  // Settings -> External requests: what was sent to outside APIs, and the switch per tool.
  cedarEgress.init({ api, toast });
  // The Private button goes after the paperclip; its note sits above the message box.
  cedarPrivate.init({ api, toast, form: els.composer, anchor: els.reasoning, before: els.input });
  cedarGuide.init({ api, toast, form: els.composer, before: els.send, stop: stopActive });
  bindLayout();
  try { state.config = await (await fetch('/api/config')).json(); } catch { toast(tr('v3.unreachable')); }
  sendMenu = cedarModels.sendMenu({ send: els.send, modelSelect: els.model, levelSelect: els.reasoning });
  cedarNotify.init({ api, authHeaders, toast, button: els.inboxBtn, current: () => state.current, onChange: () => { loadConversations(); cedarAgents.refresh(); } });
  cedarPairing.init({ api, toast });
  cedarLock.init({ toast });
  cedarSlack.init({ api, toast, authHeaders });
  cedarMcp.init({ api, toast, authHeaders });
  if (state.config.auth_required && !memoryToken) await askToken(false);
  // A browser with no language of its own takes the one another device saved on the server
  // (and reloads in it); nobody is asked.
  try { if (cedarI18n.adopt((await api('GET', '/settings'))?.locale)) return; } catch { /* the browser's own language stays */ }
  await loadModels();
  // Cedar can't answer without a model: before anything else, the page helps find or add one
  // and ends on a first task, the morning briefing (setup.js). It is skipped when cedar could
  // not be asked.
  cedarSetup.init({
    toast,
    config: () => state.config,
    run: async (prompt) => {
      await loadModels();
      if (state.current) return;
      els.input.value = prompt;
      autosize();
      updateChrome();
      await sendMessage();
    },
    schedule: async (agent) => {
      const saved = await api('POST', '/agents', agent);
      cedarAgents.refresh();
      return saved;
    },
  });
  if (state.noModels && cedarModels.loaded()) cedarSetup.open();
  // Setup that left for a model (the desktop app downloads one on a page of its own) goes on
  // at the briefing, unless a conversation was asked for.
  else if (!state.noModels && !location.hash) cedarSetup.resume();
  cedarSettings.start();
  cedarAgents.start();
  cedarActions.start();
  cedarGuide.start();
  cedarStar.start();
  await loadConversations();
  route();
  cedarNotify.start();
}

init();
