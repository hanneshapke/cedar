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
  stage: $('stage'), stageBody: $('stage-body'),
  // The bar over the results (ledger.js): fold the conversation, one kind of result, the sources, progress.
  foldBtn: $('fold-btn'), foldDot: $('fold-dot'), stageTabs: $('stage-tabs'),
  sourcesBtn: $('sources-btn'), sourcesCount: $('sources-count'), sourcesPanel: $('sources-panel'), sourcesBody: $('sources-body'), sourcesClose: $('sources-close'),
  stageProgress: $('stage-progress'), progressText: $('progress-text'), progressBar: $('progress-bar'), stageAlert: $('stage-alert'),
  hero: $('hero'), slip: document.querySelector('.slip'),
  composer: $('composer'), input: $('input'), send: $('send'), model: $('model'), reasoning: $('reasoning'),
  toast: $('toast'), announcer: $('announcer'), tokenDialog: $('token-dialog'), tokenForm: $('token-form'),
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
  showPlan, planChanged, placeDecision, renderSources, showSource, putClosing, closeTurn, restOnResult,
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
  started: null,      // the page's own start: resolves to false when it loads again instead
  opening: null,      // while a conversation opens: resolves once it has, or can't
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
  hideToastLater(message);
}

/** Long enough to read, and for as long as the pointer rests on it. */
function hideToastLater(message) {
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => {
    if (els.toast.matches(':hover')) hideToastLater(message); else els.toast.classList.remove('show');
  }, Math.max(6000, String(message).length * 80));
}

let announceTimer;
/** Say something to a screen reader, and only there. A moment later than asked, so that what is
 *  already over (an approval answered before the page was opened) is replaced before it is said;
 *  `null` takes back what is still waiting to be said. */
function announce(message) {
  clearTimeout(announceTimer);
  if (message === null) return;
  els.announcer.textContent = ''; // the same words twice are still news
  announceTimer = setTimeout(() => { els.announcer.textContent = message; }, 400);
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
  search: '<path fill="currentColor" stroke="none" d="M19.78 21.78 13.4 15.4Q12.65 15.95 11.59 16.28Q10.52 16.6 9.39 16.6Q6.4 16.6 4.32 14.53Q2.24 12.45 2.24 9.45Q2.24 6.46 4.32 4.39Q6.4 2.31 9.39 2.31Q12.38 2.31 14.46 4.39Q16.54 6.46 16.54 9.46Q16.54 10.59 16.23 11.6Q15.92 12.61 15.35 13.39L21.76 19.81ZM9.39 13.77Q11.21 13.77 12.46 12.53Q13.71 11.28 13.71 9.46Q13.71 7.63 12.46 6.39Q11.21 5.14 9.39 5.14Q7.56 5.14 6.32 6.39Q5.07 7.63 5.07 9.46Q5.07 11.28 6.32 12.53Q7.56 13.77 9.39 13.77Z"/>',
  terminal: '<path fill="currentColor" stroke="none" d="M1.24 20.71V3.29H22.76V20.71ZM4.07 17.88H19.93V8.12H4.07ZM7.5 17.38 5.72 15.6 8.29 13 5.69 10.4 7.5 8.62 11.88 13ZM11.72 17.28V14.72H18.28V17.28Z"/>',
  python: '<path fill="currentColor" stroke="none" d="M7.82 18.62 1.18 11.98 7.85 5.31 9.87 7.33 5.21 12 9.83 16.61ZM16.18 18.63 14.17 16.58 18.83 11.92 14.22 7.3 16.18 5.34 22.82 11.98Z"/>',
  file: '<path fill="currentColor" stroke="none" d="M7.68 18.36H16.34V15.84H7.68ZM7.68 14.14H16.32V11.63H7.68ZM3.15 22.88V1.12H13.83L20.85 8.11V22.88Z"/>',
  globe: '<path fill="currentColor" stroke="none" d="M12 22.88Q9.76 22.88 7.77 22.03Q5.78 21.17 4.31 19.69Q2.83 18.22 1.97 16.23Q1.12 14.24 1.12 12Q1.12 9.76 1.97 7.77Q2.83 5.78 4.31 4.31Q5.78 2.83 7.77 1.97Q9.76 1.12 12 1.12Q14.24 1.12 16.23 1.97Q18.22 2.83 19.69 4.31Q21.17 5.78 22.03 7.77Q22.88 9.76 22.88 12Q22.88 14.24 22.03 16.23Q21.17 18.22 19.69 19.69Q18.22 21.17 16.23 22.03Q14.24 22.88 12 22.88ZM11.99 19.99Q12.57 19.13 13.02 18.14Q13.48 17.16 13.78 16.13H10.22Q10.52 17.16 10.96 18.14Q11.41 19.13 11.99 19.99ZM9.2 19.55Q8.77 18.8 8.46 17.93Q8.15 17.07 7.93 16.13H5.1Q5.77 17.3 6.85 18.21Q7.92 19.11 9.2 19.55ZM14.78 19.55Q16.06 19.11 17.14 18.21Q18.22 17.3 18.89 16.13H16.07Q15.84 17.07 15.53 17.93Q15.22 18.8 14.78 19.55ZM4.17 13.94H7.49Q7.43 13.48 7.4 13Q7.36 12.52 7.36 12Q7.36 11.47 7.4 11Q7.43 10.52 7.49 10.06H4.17Q4.05 10.51 4 10.99Q3.95 11.47 3.95 12Q3.95 12.52 4 13Q4.05 13.49 4.17 13.94ZM9.72 13.94H14.27Q14.35 13.48 14.38 13Q14.41 12.52 14.41 12Q14.41 11.47 14.38 11Q14.35 10.52 14.27 10.06H9.72Q9.65 10.52 9.61 11Q9.57 11.47 9.57 12Q9.57 12.52 9.61 13Q9.65 13.48 9.72 13.94ZM16.5 13.94H19.82Q19.94 13.49 19.99 13Q20.04 12.52 20.04 12Q20.04 11.47 19.99 10.99Q19.94 10.51 19.82 10.06H16.5Q16.55 10.52 16.59 11Q16.62 11.47 16.62 12Q16.62 12.52 16.59 13Q16.55 13.48 16.5 13.94ZM16.07 7.86H18.89Q18.22 6.69 17.14 5.79Q16.06 4.89 14.78 4.45Q15.22 5.2 15.53 6.06Q15.84 6.92 16.07 7.86ZM10.22 7.86H13.78Q13.49 6.84 13.04 5.87Q12.58 4.9 11.99 3.9Q11.41 4.9 10.96 5.87Q10.52 6.84 10.22 7.86ZM5.1 7.86H7.93Q8.15 6.92 8.46 6.06Q8.77 5.2 9.2 4.45Q7.92 4.89 6.85 5.79Q5.77 6.69 5.1 7.86Z"/>',
  download: '<path fill="currentColor" stroke="none" d="M11.98 16.05 5.84 9.92 7.84 7.92 10.57 10.65V3.12H13.4V10.65L16.12 7.92L18.12 9.92ZM3.12 20.88V15.05H5.95V18.05H18.05V15.05H20.88V20.88Z"/>',
  doc: '<path fill="currentColor" stroke="none" d="M6.7 17.26H14.33V14.71H6.7ZM6.7 13.26H17.3V10.7H6.7ZM6.7 9.25H17.3V6.7H6.7ZM2.12 21.88V2.12H21.88V21.88Z"/>',
  chart: '<path fill="currentColor" stroke="none" d="M16.14 20.88V12.85H20.88V20.88ZM9.63 20.88V3.12H14.37V20.88ZM3.12 20.88V8.31H7.86V20.88Z"/>',
  weather: '<path fill="currentColor" stroke="none" d="M6.43 20.85Q3.82 20.85 1.95 19.06Q.09 17.27 .09 14.66Q.09 12.5 1.31 10.77Q2.52 9.04 4.57 8.47Q5.42 6.09 7.45 4.62Q9.49 3.15 12 3.15Q15.06 3.15 17.29 5.2Q19.52 7.24 19.82 10.34Q21.62 10.76 22.77 12.22Q23.91 13.68 23.91 15.56Q23.91 17.77 22.37 19.31Q20.84 20.85 18.63 20.85Z"/>',
  map: '<path fill="currentColor" stroke="none" d="M15.06 21.89 8.94 19.75 2.14 22.41V4.37L8.94 2.07L15.06 4.21L21.86 1.56V19.57ZM13.77 18.47V6.76L10.23 5.49V17.24Z"/>',
  recipe: '<path fill="currentColor" stroke="none" d="M6.48 22.6V13.25Q5.06 12.82 4.09 11.61Q3.13 10.4 3.13 8.83V1.57H5.87V8.82H6.48V1.57H9.22V8.82H9.83V1.57H12.57V8.83Q12.57 10.39 11.61 11.61Q10.64 12.82 9.22 13.25V22.6ZM17.31 22.6V14.47H13.97V7Q13.97 4.62 15.78 3.02Q17.58 1.42 20.05 1.53V22.6Z"/>',
  trip: '<path fill="currentColor" stroke="none" d="M4.4 21.41V9.1Q3.52 8.69 2.96 7.87Q2.4 7.05 2.4 6Q2.4 4.58 3.4 3.58Q4.39 2.59 5.82 2.59Q7.24 2.59 8.24 3.58Q9.23 4.58 9.23 6Q9.23 7.05 8.67 7.87Q8.11 8.69 7.23 9.1V18.59H10.59V2.59H19.6V14.9Q20.48 15.31 21.04 16.13Q21.6 16.95 21.6 18Q21.6 19.42 20.6 20.42Q19.61 21.41 18.19 21.41Q16.76 21.41 15.77 20.42Q14.77 19.42 14.77 18Q14.77 16.95 15.33 16.12Q15.89 15.29 16.77 14.9V5.41H13.41V21.41Z"/>',
  stocks: '<path fill="currentColor" stroke="none" d="M3.37 19.16 1.25 17.04 9.46 8.88 13.49 12.91 20.8 4.79 22.79 6.76 13.51 17.17 9.46 13.12Z"/>',
  shop: '<path fill="currentColor" stroke="none" d="M3.12 22.88V5.34H7.59Q7.6 3.56 8.89 2.34Q10.19 1.12 12 1.12Q13.81 1.12 15.11 2.34Q16.4 3.56 16.41 5.34H20.88V22.88ZM10.42 5.34H13.58Q13.56 4.74 13.1 4.34Q12.63 3.95 12 3.95Q11.37 3.95 10.9 4.34Q10.44 4.74 10.42 5.34Z"/>',
  plane: '<path fill="currentColor" stroke="none" d="M6.39 22.88V19.6L9.56 17.4V14.34L1.12 17.69V13.83L9.56 7.97V3.56Q9.56 2.55 10.27 1.83Q10.99 1.12 12 1.12Q13.01 1.12 13.74 1.83Q14.46 2.55 14.46 3.56V7.97L22.88 13.83V17.69L14.46 14.34V17.4L17.63 19.6V22.88L12 21.21Z"/>',
  memory: '<path fill="currentColor" stroke="none" d="M9.8 20.65H14.2Q14.24 21.64 13.6 22.3Q12.96 22.96 12 22.96Q11.04 22.96 10.4 22.3Q9.76 21.64 9.8 20.65ZM7.61 19.99V17.34H16.39V19.99ZM7.98 16.68Q6.01 15.55 4.83 13.6Q3.65 11.64 3.65 9.33Q3.65 5.86 6.1 3.43Q8.54 .99 12 .99Q15.46 .99 17.9 3.43Q20.35 5.86 20.35 9.33Q20.35 11.64 19.17 13.6Q17.99 15.55 16.02 16.68Z"/>',
  question: '<path fill="currentColor" stroke="none" d="M11.93 18.47Q12.56 18.47 13.01 18.02Q13.46 17.58 13.46 16.94Q13.46 16.3 13.02 15.86Q12.57 15.42 11.94 15.42Q11.3 15.42 10.85 15.86Q10.4 16.3 10.4 16.94Q10.4 17.57 10.85 18.02Q11.29 18.47 11.93 18.47ZM10.71 14.32H13.19Q13.19 13.42 13.36 12.89Q13.53 12.35 14.5 11.42Q15.14 10.83 15.53 10.19Q15.92 9.54 15.92 8.63Q15.92 7.08 14.8 6.28Q13.67 5.48 12.11 5.48Q10.47 5.48 9.46 6.34Q8.44 7.21 8.08 8.46L10.29 9.33Q10.36 8.89 10.76 8.31Q11.17 7.74 12.08 7.74Q12.75 7.74 13.1 8.12Q13.46 8.49 13.46 8.92Q13.46 9.39 13.15 9.81Q12.84 10.24 12.43 10.58Q11.23 11.65 10.97 12.17Q10.71 12.69 10.71 14.32ZM12 22.88Q9.74 22.88 7.75 22.03Q5.76 21.18 4.29 19.71Q2.82 18.24 1.97 16.25Q1.12 14.26 1.12 12Q1.12 9.73 1.97 7.74Q2.83 5.75 4.3 4.28Q5.77 2.8 7.76 1.96Q9.74 1.12 12 1.12Q14.27 1.12 16.26 1.96Q18.25 2.8 19.72 4.28Q21.2 5.75 22.04 7.74Q22.88 9.74 22.88 12Q22.88 14.27 22.04 16.25Q21.2 18.23 19.72 19.7Q18.25 21.17 16.26 22.03Q14.27 22.88 12 22.88Z"/>',
  sound: '<path fill="currentColor" stroke="none" d="M3 9v6h4l5 5V4L7 9H3zm13.5 3c0-1.77-1.02-3.29-2.5-4.03v8.05c1.48-.73 2.5-2.25 2.5-4.02zM14 3.23v2.06c2.89.86 5 3.54 5 6.71s-2.11 5.85-5 6.71v2.06c4.01-.91 7-4.49 7-8.77s-2.99-7.86-7-8.77z"/>',
  image: '<path fill="currentColor" stroke="none" d="M5.51 17.41H18.49L14.29 11.75L11.25 15.84L8.96 12.79ZM2.24 21.76V2.24H21.76V21.76Z"/>',
  tool: '<path fill="currentColor" stroke="none" d="M17.84 22.1 10.87 15.06Q10.44 15.21 9.94 15.28Q9.45 15.35 8.91 15.35Q6.19 15.35 4.29 13.43Q2.38 11.5 2.38 8.78Q2.38 7.7 2.71 6.72Q3.03 5.75 3.6 4.93L7.41 8.75L8.87 7.29L5.02 3.48Q5.81 2.92 6.82 2.59Q7.83 2.26 8.91 2.26Q11.64 2.26 13.56 4.16Q15.47 6.06 15.47 8.78Q15.47 9.28 15.4 9.77Q15.34 10.26 15.19 10.75L22.18 17.69Z"/>',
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

/** Search results as cedar formats them: "1. Title\n   url (age)\n   snippet". */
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
  if (chevron) head.insertAdjacentHTML('beforeend', '<svg class="chev" viewBox="0 0 24 24" aria-hidden="true"><path fill="currentColor" stroke="none" d="M12.07 11.98 7.42 7.34 9.4 5.36 16.02 11.98 9.4 18.59 7.42 16.62Z"/></svg>');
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
    if (tool.view) cedarTrust.sources.cite(md, tool.view.sources, { onClick: (s, e) => showSource(tool.view, s, e) });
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
  // The messages themselves are articles, named by who wrote them, so a screen reader can go from
  // one to the next; what happens between them is not.
  const message = cls === 'user' || cls === 'cedar';
  const el = h(message ? 'article' : 'div', `note ${cls}`);
  if (who) el.append(h('div', 'who', who));
  if (message) el.setAttribute('aria-label', el.textContent);
  const body = h('div', cls === 'cedar' ? 'md' : '', html);
  if (cls === 'cedar') cedarImages.hydrate(body, { onLoad: keepNotesAtEnd });
  if (cls === 'cedar' && view) cedarTrust.sources.cite(body, view.sources, { onClick: (s, e) => showSource(view, s, e) });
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
  // The steps go by unspoken; that Cedar waits for the reader does not.
  if (view === state.activeTurn && !view.done) announce([tr('v3.waitingOk'), tr('v3.waitingPlan'), tr('guide.waiting')].includes(text) ? text : null);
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
      // One the run doesn't wait on leaves the reader nothing to do, so it isn't shown.
      if (d.awaiting !== false) showPlan(view, { ...d, created_at: event.created_at }, true);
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
        // A setting Cedar pointed to is a card with the button that opens it or turns it on.
        const setup = tool.name === 'cedar_help' && !tool.is_error && cedarHelp.parse(tool.output);
        if (setup) placeDecision(view, cedarHelp.element(setup), tr('help.heading'));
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
    announce(event.type === 'run.failed' ? tr('v3.announce.failed')
      : event.type === 'run.cancelled' ? tr('v3.stopped')
      : d.stop_reason === 'ask_user' ? tr('v3.announce.question') : tr('v3.announce.answered'));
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
    const del = h('button', 'del', '<svg viewBox="0 0 24 24" aria-hidden="true"><path fill="currentColor" stroke="none" d="M4.02 21.88V5.98H2.88V3.15H8.82V1.84H15.21V3.15H21.16V5.98H20.02V21.88ZM6.85 19.05H17.19V5.98H6.85ZM8.45 17.1H11.14V7.93H8.45ZM12.91 17.1H15.6V7.93H12.91ZM6.85 5.98H17.12V19.05H6.85Z"/></svg>');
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
  state.opening = null;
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
  state.opening = null;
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

/**
 * Wait for what the address names to be open, while the page starts or a conversation loads.
 * Resolves to false if the address is another one by then: the conversation isn't there, or the
 * person went elsewhere.
 */
async function arrived() {
  const going = location.hash;
  if (await state.started === false) return false;
  // There and back in the meantime: the first opening came to nothing, a later one is under way.
  let at;
  do { at = state.loadToken; await state.opening; } while (at !== state.loadToken);
  return location.hash === going;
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

/** The paperclip takes documents for any model, and images while the chosen one (or the default) does. */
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
  // (While a conversation opens, `current` is still the one before.)
  if (m) { if (state.opening || state.current?.id !== m[1]) state.opening = openConversation(m[1]); } else showNewChat();
}

/** To a new chat, from anywhere, with the cursor in the message box. */
function startChat() {
  closeDrawer();
  if (location.hash && location.hash !== '#/') location.hash = '#/';
  els.input.focus();
}

/**
 * Cedar was summoned (summon.js): a new chat to type in. Or this one, if it would lose something:
 * leaving a private chat deletes it, the files chosen for a message go with the chat, and steps
 * on the screen (guide.js) stop without theirs. From the Agents page, say, it goes back to that
 * one, but not to files chosen for a chat that has yet to start: going there drops them.
 */
function summoned() {
  const stays = state.current?.private || cedarAttach.count() > 0 || cedarGuide.onScreen(state.activeTurn?.started);
  if (!stays) { startChat(); return; }
  if (state.onPage && !state.current) return;
  closeDrawer();
  if (state.onPage) location.hash = `#/c/${state.current.id}`;
  els.input.focus();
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
  // skill commands, code and quotes again.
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
  const attachments = typed ? cedarAttach.payload() : [];
  const inPrivate = cedarPrivate.wanted();
  try {
    // While the page starts or a conversation opens, the message waits for it. It stays in the box
    // if it can't go there: a response is running, or it was for a private chat.
    if (!(await arrived()) || state.activeTurn || (inPrivate && state.current)) return false;
    const token = state.loadToken;
    let conversation = state.current;
    if (!conversation) {
      // A private chat (private.js) is in no list, here as on the server.
      conversation = await api('POST', '/conversations', inPrivate ? { private: true } : {});
      // Elsewhere by now: the message still goes, and the page stays there.
      if (token === state.loadToken) state.current = conversation;
      await cedarSettings.beforeSend(conversation);
      if (token === state.loadToken) {
        history.pushState(null, '', `#/c/${conversation.id}`);
        route();   // pushState fires no hashchange, and the pages note here which chat "Back to chat" opens
      }
    }
    const body = { content, locale: cedarI18n.locale, timezone: (() => { try { return Intl.DateTimeFormat().resolvedOptions().timeZone || undefined; } catch { return undefined; } })() };
    if (els.model.value) body.model = els.model.value;
    if (els.reasoning.value) body.reasoning = els.reasoning.value;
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
      // Only once sent, so a failed send keeps the text and the files; and only what was sent, so
      // what was typed or attached meanwhile stays for the next message.
      cedarSkills.clearSent(els.input, content);
      cedarAttach.clear(attachments);
      autosize();
    }
    // Elsewhere by now: only the list has to know. A private chat is in none, and ends when left.
    if (token !== state.loadToken) {
      if (inPrivate) cedarPrivate.leave(conversation);
      loadConversations();
      return true;
    }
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
// Rename, making an agent, What Cedar knows, Settings, the run's details and Delete live in the
// More menu (more-menu.js opens and closes it), on the home screen and in a conversation alike.

els.renameItem.addEventListener('click', startRename);

// -- wiring ------------------------------------------------------------------------------------

els.composer.addEventListener('submit', (e) => { e.preventDefault(); sendMessage(); });
els.input.addEventListener('input', () => { autosize(); updateChrome(); });
els.input.addEventListener('keydown', (e) => {
  // Tab takes the example task being shown into the message box, in full.
  const example = e.key === 'Tab' && !e.shiftKey && !els.input.value && typewriter.prompt();
  if (example) { e.preventDefault(); els.input.value = example; autosize(); updateChrome(); return; }
  if (cedarPrompt.sends(e)) { e.preventDefault(); sendMessage(); } else cedarPrompt.edit(e);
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
  startChat();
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
  if (e.key === 'Escape' && drawerOpen()) closeDrawer();
});
narrow.addEventListener('change', narrowChanged);

async function init() {
  cedarImages.init({ fetchFile: fetchWorkspaceFile, open: cedarViewer.open, download: downloadFile });
  cedarViewer.init({ fetchFile: fetchWorkspaceFile, renderMarkdown, download: downloadFile });
  cedarAgents.init({ api, toast, renderMarkdown });
  cedarActions.init({ api, toast });
  cedarFollowUp.init({ api, toast });
  cedarHelp.init({ api, toast, authHeaders });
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
  cedarMcp.init({ api, toast, authHeaders, config: () => state.config });
  if (state.config.auth_required && !memoryToken) await askToken(false);
  // A browser with no language of its own takes the one another device saved on the server
  // (and reloads in it); nobody is asked.
  try { if (cedarI18n.adopt((await api('GET', '/settings'))?.locale)) return false; } catch { /* the browser's own language stays */ }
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
  cedarMcp.start();
  cedarAgents.start();
  cedarActions.start();
  cedarGuide.start();
  cedarStar.start();
  await loadConversations();
  route();
  cedarNotify.start();
  cedarSummon.start(els.input, summoned);
}

// A start that fails holds no message back.
state.started = init().catch((e) => { console.error(e); });
