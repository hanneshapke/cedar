#!/usr/bin/env node
// Check that the web chat can be used with a keyboard and a screen reader (ACCESSIBILITY.md): axe
// over every page in light and dark, and what axe can't see: that an answer is announced, that
// focus stays in the drawer, that code and quotes show in what is written, that the tools chosen are
// the ones saved, that nothing falls off a page zoomed to 400%, that a double-click on the
// microphone leaves none open, that the Cedar app hears all a page asks it for, that a page the app
// summons is ready to type in, with nothing lost, and that Settings changes the shortcut that
// summons it.
//
//   cd chat/a11y && npm install && npx playwright install chromium
//   node check.js        with cedar and cedar-chat running (no model or Docker needed)
//
// CHAT_URL is cedar-chat's address, http://127.0.0.1:3000 by default. The conversation the pages
// show is made up here, in the browser: nothing is written to the server.
'use strict';

const { chromium } = require('playwright');
const axe = require('axe-core');

const URL = process.env.CHAT_URL || 'http://127.0.0.1:3000';
const RULES = ['wcag2a', 'wcag2aa', 'wcag21a', 'wcag21aa', 'wcag22aa', 'best-practice'];
const CHAT = '11111111-1111-4111-8111-111111111111';
const TURN = '22222222-2222-4222-8222-222222222222';
const WIDE = { width: 1280, height: 860 };
const ZOOMED = { width: 320, height: 256 }; // 1280 x 1024 at 400%

const problems = [];
let checks = 0;
function check(ok, what) {
  checks++;
  if (!ok) problems.push(what);
}

const now = new Date().toISOString();
const conversation = { id: CHAT, title: 'Monthly spending', model: null, reasoning: null, unread: false, needs_answer: false, private: false, created_at: now, updated_at: now };
const FORMATTED = 'Why is `a < b` false?\n\n> it was <b>true</b>\n> before\n\n```js\nif (a < b) {\n  run();\n}\n```\n>50% of *runs* fail';
const turn = (status) => ({ id: TURN, conversation_id: CHAT, seq: 1, run_id: TURN, prompt: 'How much did I spend?', status, final_text: null, error: null, stop_reason: null, finished_at: null, seen: true, attachments: [], rating: null, created_at: now });
const MODEL = { id: 'm', label: 'A model', model: 'a-model', reasoning_levels: ['none', 'high'], default_reasoning: null, is_default: true, multimodal: true };
const WORK = [
  ['run.started', {}],
  ['assistant.reasoning', { text: 'Thinking about it' }],
  ['tool.call', { id: 'a', name: 'bash', input: { command: 'ls' } }],
  ['tool.result', { id: 'a', output: 'total.csv', duration_ms: 120 }],
  ['tool.call', { id: 'b', name: 'bash', input: { command: 'false' } }],
  ['tool.result', { id: 'b', output: 'exit 1', is_error: true, duration_ms: 30 }],
  ['assistant.text', { text: '# Summary\n\nYou spent **more** in March. See [the source](https://example.com).\n\n| Month | Total |\n|---|---|\n| Jan | 100 |\n\n```py\nprint(1)\n```' }],
];
const asked = (state, more) => ({ turn_id: TURN, conversation_id: CHAT, state, title: 'Monthly spending', prompt: 'How much did I spend?', created_at: now, agent: null, ...more });
const TODAY = {
  day: now.slice(0, 10), today: true, timezone: 'UTC', generated_at: now, needs_you: 2, outbox: [], ahead: [], standing: [], watching: [],
  earlier: [asked('done', { summary: 'You spent more in March.' }), asked('failed', { error: 'The model did not answer.' }), asked('stopped')],
  now: [
    asked('waiting', { waits: [{ kind: 'approval', key: 'approval:ap', reason: 'It deletes a file.' }] }),
    asked('waiting', { waits: [{ kind: 'plan', key: 'plan', steps: [{ id: '1', title: 'Add it up' }] }] }),
    asked('asking', { summary: 'Which month?' }),
    asked('working', { progress: { steps: 2, doing: 'bash' } }),
  ],
};
const APPROVAL = ['approval.required', { id: 'ap', tool: 'bash', input: { command: 'rm total.csv' }, reason: 'It deletes a file.' }];
const STEPS = [
  ['run.started', { guide: true }],
  ['assistant.text', { text: 'It takes two clicks.' }],
  ['guide.step', { id: 's', number: 1, text: 'Click Format' }],
];
const PLAN = [
  ['run.started', {}],
  ['assistant.text', { text: 'Here is how I would do it.' }],
  ['plan', { steps: [{ id: '1', title: 'Add up March' }, { id: '2', title: 'Write a report' }] }],
];
const ACTION = { id: TURN, name: 'format_a_page', title: 'Format a page', steps: ['Click Format'], runs_on: 'browser', uses: 0, secrets: [{ name: 'password', label: 'The site', saved: true }] };
const QUESTION = [
  ['run.started', {}],
  ['assistant.text', { text: 'I need to know one thing.' }],
  ['tool.call', { id: 'q', name: 'ask_user', input: {} }],
  ['tool.result', { id: 'q', output: JSON.stringify({ questions: [{ question: 'Which month?' }] }) }],
  ['run.completed', { stop_reason: 'ask_user' }],
];
const DONE = ['run.completed', { final_text: 'done', stop_reason: 'end_turn' }];
const SAID = 'What I said';

/**
 * A page whose conversation is the made-up one, with these events; without a last event the run goes on.
 * With `heard`, a list, the page is in the Cedar app, and the list gets what it asks the app for:
 * only what the app says it `can` do. With `hangs`, a picture on the page never comes. `platform` is
 * what the browser says it runs on.
 */
async function open(browser, path, { events = [...WORK, DONE], status = 'completed', prompt, setup = false, voice = false, heard = null, can = 'GUIDE', isPrivate = false, hangs = false, platform = null, ...options } = {}) {
  const context = await browser.newContext({ viewport: WIDE, serviceWorkers: 'block', locale: 'en-US', ...options });
  const page = await context.newPage();
  page.setDefaultTimeout(8000);
  page.on('pageerror', (e) => problems.push(`${path}: ${e.message}`));
  await page.route('**/api/conversations', (r) => (r.request().method() === 'GET' ? r.fulfill({ json: { conversations: [conversation] } }) : r.continue()));
  await page.route(`**/api/conversations/${CHAT}`, (r) => r.fulfill({ json: { conversation: { ...conversation, private: isPrivate }, turns: [{ ...turn(status), ...(prompt && { prompt }) }], followups: [], limitations: [], agent: null } }));
  await page.route('**/api/timeline?*', (r) => r.fulfill({ json: { ...TODAY, today: !r.request().url().includes('day=') } }));
  let served = false;
  await page.route('**/api/turns/*/events*', (r) => {
    if (served) return undefined; // the run goes on: nothing more to say, and the request stays open
    served = true;
    const body = events.map(([type, data], i) => `id: ${i + 1}\nevent: ${type}\ndata: ${JSON.stringify({ seq: i + 1, type, data, created_at: now })}\n\n`).join('');
    return r.fulfill({ contentType: 'text/event-stream', body });
  });
  if (voice) {
    await page.route('**/api/voice', (r) => r.fulfill({ json: { enabled: true, state: 'ready', max_seconds: 120 } }));
    await page.route('**/api/voice/transcribe', (r) => r.fulfill({ json: { text: SAID } }));
  }
  // The app's window catches these addresses and the page stays (desktop/src/window.rs), as it does
  // on a 204. In a browser nothing catches them.
  await page.route('**/__cedar-app/**', (r) => {
    const request = r.request().url().split('/__cedar-app/')[1];
    if (heard) heard.push(request);
    else problems.push(`${path}: asks the Cedar app for ${request}, in a browser`);
    return r.fulfill({ status: 204 });
  });
  if (heard) {
    await page.addInitScript((what) => { window.__CEDAR_DESKTOP_APP__ = window[`__CEDAR_DESKTOP_${what}__`] = true; }, can);
    await page.route('**/api/settings', async (r) => {
      const response = await r.fetch();
      const json = await response.json();
      return r.fulfill({ response, json: { ...json, defaults: { ...json.defaults, guide: true } } });
    });
  }
  if (platform) await page.addInitScript((platform) => Object.defineProperty(navigator, 'platform', { value: platform }), platform);
  // Without a model every page leads to the setup, which is checked by itself.
  if (!setup) await page.route('**/api/models', (r) => r.fulfill({ json: { models: [MODEL], selection: true } }));
  if (hangs) {
    await page.route('**/never.png', () => {});
    await page.addInitScript(() => document.addEventListener('DOMContentLoaded', () => document.body.append(Object.assign(new Image(), { src: '/never.png' }))));
  }
  await page.goto(URL + path, { waitUntil: hangs ? 'domcontentloaded' : 'load' });
  if (setup) await page.locator('.cedar-setup').waitFor();
  else if (path.includes(CHAT)) await page.locator('.note.cedar').waitFor({ state: 'attached' });
  else if (path === '/today/') await page.locator('#now-list .card').first().waitFor();
  await page.waitForTimeout(400);
  return page;
}

/** Closes a page of the app's, whose settings `open` may still be passing on from the server. */
async function close(page) {
  await page.unrouteAll({ behavior: 'ignoreErrors' });
  await page.context().close();
}

/** Settings is in the More menu. */
async function openSettings(page) {
  await page.click('#more-btn');
  await page.click('#settings-btn');
}

/** Cedar is locked, from another device say: the lock screen comes over what the page shows. */
async function lock(page) {
  await page.route('**/api/config', (r) => r.fulfill({ json: { locked: true } }));
  await page.route('**/api/conversations', (r) => r.fulfill({ status: 423, json: {} }));
  await page.evaluate(() => fetch('/api/conversations'));
  await page.locator('.cedar-lock[open]').waitFor();
}

async function scan(page, name) {
  await page.waitForTimeout(300); // what fades in has its real colours only then
  await page.evaluate(axe.source);
  const { violations } = await page.evaluate((values) => window.axe.run(document, { runOnly: { type: 'tag', values } }), RULES);
  check(!violations.length, violations.map((v) => `${name}: ${v.id} (${v.impact}): ${v.help}\n${v.nodes.slice(0, 5).map((n) => `    ${n.target.join(' ')}: ${(n.any[0] || n.all[0] || n.none[0])?.message}`).join('\n')}`).join('\n  '));
}

async function pages(browser, colorScheme) {
  const setup = await open(browser, '/chat/', { colorScheme, setup: true });
  await scan(setup, `${colorScheme} setup`);
  for (const path of ['/chat/', `/chat/#/c/${CHAT}`, '/chat/#/agents', '/chat/#/knows', '/chat/#/actions', '/today/']) {
    const page = await open(browser, path, { colorScheme });
    await scan(page, `${colorScheme} ${path}`);
    await page.context().close();
  }
}

async function settings(browser, colorScheme) {
  const page = await open(browser, '/chat/', { colorScheme });
  await openSettings(page);
  const items = page.locator('#settings-nav button');
  await items.first().waitFor();
  const n = await items.count();
  check(n > 5, `settings: only ${n} pages`);
  for (let i = 0; i < n; i++) {
    await items.nth(i).click();
    await scan(page, `${colorScheme} settings, ${await items.nth(i).innerText()}`.replace(/\s+/g, ' '));
  }
}

/** The tools chosen in Settings, and for a new chat, are the ones saved, also when an MCP server is
 *  removed before that. Over a made-up list. */
async function tools(browser) {
  const page = await open(browser, '/chat/');
  let saved = { ...await page.evaluate(() => fetch('/api/settings').then((r) => r.json())), tools: null };
  const group = (id, label, more) => ({ id, label, available: true, tools: [{ name: `${label}_read` }], ...more });
  const server = (id, label) => group(`mcp:${id}`, label, { parent: 'mcp' });
  let groups = [group('weather', 'Weather'), group('mcp', 'MCP servers'), server('tickets', 'Tickets'), server('wiki', 'Wiki')];
  await page.route('**/api/tools', (r) => r.fulfill({ json: { groups } }));
  await page.route('**/api/settings', (r) => {
    if (r.request().method() === 'GET') return r.fulfill({ json: saved });
    const put = r.request().postDataJSON();
    // As cedar-chat does: a name that is neither offered nor already saved is refused.
    const unknown = put.tools?.find((t) => !groups.some((g) => g.id === t) && !saved.tools?.includes(t));
    if (unknown) return r.fulfill({ status: 400, json: { error: { message: `cedar offers no tool or tool group ${unknown}` } } });
    saved = { ...saved, ...put };
    return r.fulfill({ json: saved });
  });
  let given;
  await page.route('**/api/conversations', (r) => (r.request().method() === 'POST' ? r.fulfill({ status: 201, json: conversation }) : r.fallback()));
  await page.route(`**/api/conversations/${CHAT}/tools`, (r) => {
    given = r.request().postDataJSON().tools;
    return r.fulfill({ json: { tools: given } });
  });
  await page.route(`**/api/conversations/${CHAT}/messages`, (r) => r.fulfill({ status: 400, json: { error: { message: 'no' } } }));
  const flip = (name) => page.locator('#prefs-tools-section').getByRole('switch', { name, exact: true }).click();
  const shown = async () => (await page.locator('#prefs-tools-section [role=switch]').evaluateAll((all) => all.map((s) => {
    const part = s.parentElement.querySelector('.cedar-set-row-part')?.textContent;
    return `${s.getAttribute('aria-label')}: ${s.getAttribute('aria-checked')}${part ? ` (${part})` : ''}`;
  }))).join(', ');
  const save = async () => {
    await page.click('#settings-save');
    await page.waitForTimeout(300);
    return `${await page.locator('#settings-status').textContent()} ${JSON.stringify(saved.tools)}`;
  };
  await page.click('.cedar-set-chip');
  await page.locator('.cedar-set-menu').getByRole('checkbox', { name: /^Wiki/ }).uncheck();
  await page.click('.cedar-set-menu .primary');
  await page.click('#more-btn');
  await page.click('#settings-btn');
  await page.click('#settings-nav button[data-page="tools"]');

  await flip('Tickets');
  const off = await save();
  check(off === 'Saved ["weather","mcp:wiki"]', `with an MCP server switched off, saving gives ${off}`);
  check(await shown() === 'Weather: true, MCP servers: true (1 of 2 on), Tickets: false, Wiki: true', `with an MCP server switched off and saved, Tools shows ${await shown()}`);

  await flip('Wiki');
  await flip('Tickets');
  groups = groups.filter((g) => g.id !== 'mcp:tickets');
  await page.evaluate(() => document.dispatchEvent(new CustomEvent('cedar-tools-changed'))); // as mcp.js does
  await page.waitForTimeout(300);
  check(await shown() === 'Weather: true, MCP servers: false, Wiki: false', `with a change unsaved and an MCP server removed, Tools shows ${await shown()}`);
  const after = await save();
  check(after === 'Saved ["weather"]', `with a change unsaved and an MCP server removed, saving gives ${after}`);

  await page.click('#settings-close');
  await page.fill('#input', 'Hello');
  await page.press('#input', 'Enter');
  await page.waitForTimeout(300);
  check(JSON.stringify(given) === '["weather"]', `a new chat whose choice named an MCP server removed since gets ${JSON.stringify(given)}`);
  await page.context().close();
}

const announced = (page, words) => page.waitForFunction((w) => document.getElementById('announcer').textContent === w, words, { timeout: 4000 }).then(() => true, () => false);

async function announcements(browser) {
  const path = `/chat/#/c/${CHAT}`;
  for (const [events, words] of [
    [[...WORK, DONE], 'Cedar has answered.'],
    [[...WORK, ['run.completed', { stop_reason: 'ask_user' }]], 'Cedar needs your answer.'],
    [[...WORK, ['run.failed', { error: 'no' }]], 'Cedar could not finish the answer.'],
    [[...WORK, APPROVAL], 'Waiting for your OK'],
  ]) {
    const page = await open(browser, path, { events, status: 'running' });
    check(await announced(page, words), `not announced: "${words}", but "${await page.locator('#announcer').textContent()}"`);
    if (events.includes(APPROVAL)) await scan(page, 'an approval');
    await page.context().close();
  }
  // Opening a conversation that was over long ago is no news.
  const page = await open(browser, path);
  await page.waitForTimeout(600);
  check(await page.locator('#announcer').textContent() === '', 'an old answer is announced');
}

async function keyboard(browser) {
  const page = await open(browser, `/chat/#/c/${CHAT}`);
  check(await page.getByRole('article', { name: /^You/ }).count() === 1, 'the message is no article named by who wrote it');
  check(await page.getByRole('article', { name: 'Cedar' }).count() === 1, 'the answer is no article named by who wrote it');

  const work = page.locator('.work-sum');
  const before = await work.getAttribute('aria-expanded');
  await work.press('Enter');
  check(before === 'true' && await work.getAttribute('aria-expanded') === 'false', 'the fold of steps does not say whether it is open');

  const splitter = page.locator('#splitter');
  const at = Number(await splitter.getAttribute('aria-valuenow'));
  await splitter.press('ArrowRight');
  check(at > 0 && Number(await splitter.getAttribute('aria-valuenow')) === at + 24, 'the splitter does not say where it stands');

  // The bar over the results: one kind of result at a time, the sources, the conversation folded away.
  const steps = page.locator('.stage-tab[data-tab="steps"]');
  check(await steps.count() === 0, 'tabs are offered though there is one kind of result');
  const fold = page.locator('#fold-btn');
  await fold.press('Enter');
  check(await fold.getAttribute('aria-pressed') === 'true' && !(await page.locator('#notes').isVisible()) && await page.locator('#input').isVisible(), 'folding the conversation away does not leave the message box');
  await fold.press('Enter');
  check(await fold.getAttribute('aria-pressed') === 'false' && await page.locator('#notes').isVisible(), 'the folded conversation does not come back');

  await page.locator('#chats-btn').press('Enter');
  await scan(page, 'the drawer');
  const outside = new Set();
  for (let i = 0; i < 20; i++) {
    await page.keyboard.press('Tab');
    const id = await page.evaluate(() => { const e = document.activeElement; return e === document.body || e.closest('#drawer') ? '' : e.id || e.className; });
    if (id) outside.add(id);
  }
  check(!outside.size, `Tab leaves the open drawer: ${[...outside].join(', ')}`);
  await page.keyboard.press('Escape');
  check(await page.evaluate(() => document.activeElement.id) === 'chats-btn', 'closing the drawer loses the focus');

  await page.locator('#more-btn').press('Enter');
  await scan(page, 'the More menu');
}

/** Files to send: the chip of a document with its button, and a refusal, announced as every notice is. */
async function attachments(browser, colorScheme) {
  const page = await open(browser, `/chat/#/c/${CHAT}`, { colorScheme });
  const docx = 'application/vnd.openxmlformats-officedocument.wordprocessingml.document';
  await page.locator('form input[type=file][multiple]').setInputFiles([
    { name: 'contract.docx', mimeType: docx, buffer: Buffer.from('PK\x03\x04') },
    { name: 'locked.docx', mimeType: docx, buffer: Buffer.from('not a ZIP archive') },
  ]);
  await page.getByRole('button', { name: 'Remove contract.docx' }).waitFor();
  const refused = page.getByRole('status').filter({ hasText: "Cedar can't read locked.docx" });
  check(await refused.waitFor().then(() => true, () => false), 'a document that is refused is not announced');
  await scan(page, `${colorScheme} files to send`);
}

/** Code and quotes (prompt-format.js): in the box as they are typed, and in the sent message. */
async function formatting(browser) {
  for (const [path, id] of [['/chat/', '#input'], ['/today/', '#ask-input']]) {
    const page = await open(browser, path);
    let sent = 0;
    await page.route(/\/api\/(conversations|asks)$/, (r) => {
      if (r.request().method() !== 'POST') return r.fallback();
      sent++;
      return r.fulfill({ status: 400, json: { error: { message: 'no' } } });
    });
    const box = page.locator(id);
    await box.click();
    await page.keyboard.type('Fix `this`');
    await page.keyboard.press('Shift+Enter');
    await page.keyboard.type('> quoted');
    await page.keyboard.press('Shift+Enter');
    check((await box.inputValue()).endsWith('> quoted\n> '), `${path}: a new line does not go on with the quote`);
    await page.keyboard.press('Shift+Enter');
    await page.keyboard.type('```js');
    await page.keyboard.press('Enter');
    await page.keyboard.type('a();');
    await page.keyboard.press('Enter');
    check(sent === 0 && await box.inputValue() === 'Fix `this`\n> quoted\n```js\na();\n', `${path}: Enter in a code block is no new line`);
    const marks = () => page.locator('.cedar-skill-layer').evaluate((l) => ['code', 'quote', 'block'].map((k) => l.querySelector(`.cedar-prompt-${k}`)?.textContent.replace('\u200b', '')));
    check(JSON.stringify(await marks()) === JSON.stringify(['`this`', '> quoted\n', '```js\na();\n']), `${path}: code and quotes are not marked: ${JSON.stringify(await marks())}`);
    const seen = await page.locator('.cedar-skill-layer').evaluate((l) => {
      const c = l.cloneNode(true);
      c.querySelectorAll('.cedar-prompt-mark').forEach((m) => m.remove());
      return c.textContent.replace('\u200b', '');
    });
    check(seen === 'Fix this\nquoted\njs\na();\n', `${path}: the characters that make code and quotes are still seen: ${JSON.stringify(seen)}`);
    for (const more of ['', '```', '\nand then\n\n']) {
      await box.evaluate((e, m) => { e.value += m; e.dispatchEvent(new Event('input', { bubbles: true })); }, more);
      const [own, layer] = await page.evaluate((i) => {
        const e = document.querySelector(i);
        const l = document.querySelector('.cedar-skill-layer');
        e.style.height = l.style.height = '0'; // so each says how tall its text is
        e.style.minHeight = '0';
        const heights = [e.scrollHeight, l.scrollHeight];
        e.style.height = e.style.minHeight = '';
        e.dispatchEvent(new Event('input', { bubbles: true }));
        return heights;
      }, id);
      check(Math.abs(own - layer) <= 1, `${path}: the box's text is ${own}px tall, the layer behind it ${layer}px`);
    }
    await box.press('Enter');
    await page.waitForTimeout(300);
    check(sent === 1, `${path}: Enter after a closed code block does not send`);
    await box.fill('```');
    await box.press('Control+Enter');
    await page.waitForTimeout(300);
    check(sent === 2, `${path}: Ctrl+Enter in a code block does not send`);
    await box.fill('> one');
    await box.press('Home');
    await box.press('ArrowRight');
    await box.press('ArrowRight');
    await box.press('Backspace');
    check(await box.inputValue() === 'one', `${path}: Backspace does not take a line out of the quote`);
    await box.press('Control+z');
    check(await box.inputValue() === '> one', `${path}: undo does not bring the quote back`);
    await box.fill('>= 3 and 2 > 1');
    check(!await box.evaluate((e) => e.classList.contains('cedar-skill-colored')), `${path}: a comparison is taken for a quote`);
    await page.context().close();
  }
  for (const colorScheme of ['light', 'dark']) {
    const page = await open(browser, `/chat/#/c/${CHAT}`, { prompt: FORMATTED, colorScheme });
    const note = page.locator('.note.user');
    const shown = [await note.locator('p > code').textContent(), await note.locator('blockquote').textContent(), await note.locator('pre').textContent(), await note.locator('.md > p').last().textContent()];
    check(JSON.stringify(shown) === JSON.stringify(['a < b', 'it was <b>true</b>\nbefore', 'if (a < b) {\n  run();\n}', '>50% of *runs* fail']), `a sent message shows its code and quotes as ${JSON.stringify(shown)}`);
    await scan(page, `${colorScheme} code and quotes in a message`);
    await page.context().close();
  }
}

/** Nothing shows until the microphone is open, so people click again: that opens no second one. */
async function microphone(browser) {
  const page = await open(browser, '/chat/', { voice: true });
  // It opens only once both clicks are done, however fast this computer is.
  await page.evaluate(() => {
    const ask = navigator.mediaDevices.getUserMedia.bind(navigator.mediaDevices);
    const clicked = new Promise((resolve) => { window.clicked = resolve; });
    window.microphones = [];
    navigator.mediaDevices.getUserMedia = async (what) => {
      const stream = await ask(what);
      window.microphones.push(stream);
      await clicked;
      return stream;
    };
  });
  const button = page.locator('.cedar-voice-btn');
  await button.dblclick();
  await page.evaluate(() => window.clicked());
  await page.locator('.cedar-voice-btn.recording').waitFor();
  await page.waitForTimeout(700); // something is recorded
  await button.click();
  await page.waitForFunction((said) => document.getElementById('input').value === said && !document.querySelector('.cedar-voice-btn.writing'), SAID);
  const left = await page.evaluate(() => window.microphones.filter((stream) => stream.active).length);
  check(left === 0, `after a double-click on the microphone and a stop, ${left} microphone(s) still open`);
}

/** Waits until the app has `heard` as many requests as `expected`: they are those, in that order. */
async function hears(page, heard, expected, on) {
  for (let i = 0; i < 80 && heard.length < expected.length; i++) await page.waitForTimeout(100);
  check(heard.join() === expected.join(), `${on}: the app heard "${heard.join(', ')}", not "${expected.join(', ')}"`);
}

/** What a page asks the Cedar app for in one go gets there: all of it, in order, the first at once. */
async function askingTheApp(browser) {
  for (const { path, atOpen, clicks, asks } of [
    // Dismisses an update and opens the menu of "Show me how", which looks for the displays.
    { path: '/chat/', atOpen: ['guide/displays'], clicks: ['.cedar-update-close', '.cedar-guide-pick'], asks: ['update/dismiss', 'guide/displays'] },
    { path: '/today/', atOpen: [], clicks: ['.cedar-update-close'], asks: ['update/dismiss'] },
  ]) {
    const heard = [];
    const page = await open(browser, path, { heard });
    await hears(page, heard, atOpen, path);
    await page.evaluate(() => cedarUpdate.fromApp({ available: true, version: '2.0.0', current: '1.0.0' }));
    await page.clock.install();
    await page.clock.pauseAt(Date.now() + 1000); // what waits for a time now waits for good
    heard.length = 0;
    await page.evaluate((buttons) => buttons.forEach((b) => document.querySelector(b).click()), clicks);
    await hears(page, heard, asks.slice(0, 1), path);
    await page.clock.resume();
    await hears(page, heard, asks, path);
  }
  // What the page asks by itself while it loads would cut that short, so it waits, but what a
  // person clicks goes ahead of it. A picture that never comes stops nothing.
  for (const { can, byItself } of [{ can: 'GUIDE', byItself: 'guide/displays' }, { can: 'SUMMON', byItself: 'summon/ready' }]) {
    const heard = [];
    const page = await open(browser, '/chat/', { heard, can, hangs: true });
    await page.waitForTimeout(1000);
    check(!heard.length, `the app hears "${heard.join(', ')}" from a page that is still loading`);
    await page.evaluate(() => {
      cedarUpdate.fromApp({ available: true, version: '2.0.0', current: '1.0.0' });
      document.querySelector('.cedar-update-close').click();
    });
    await hears(page, heard, ['update/dismiss', byItself], 'a page that never finishes loading');
    await close(page);
  }
}

/**
 * Cedar is summoned with its shortcut, and the app tells the page: one can type at once, in a new
 * chat, or in this one where a new one would lose something. With more to lose, nothing moves.
 */
async function summoned(browser) {
  const attach = (page) => page.setInputFiles('#composer input[type=file]', { name: 'a.csv', mimeType: 'text/csv', buffer: Buffer.from('1') });
  const agents = (page) => page.evaluate(() => { location.hash = '#/agents'; });
  const steps = async (page) => {
    await page.evaluate(() => cedarActions.fromSteps({ title: 'Format a page', steps: ['Click Format'], runs_on: 'own_computer' }));
    await page.locator('.cedar-act-stage form').waitFor();
  };
  const agentFromChat = async (page) => {
    await page.route('**/compact', (r) => r.fulfill({ json: { prompt: 'Add up what I spent.' } }));
    await page.evaluate((id) => { location.hash = `#/agents/new?from=${id}`; }, CHAT);
    await page.locator('.cedar-ag-form').waitFor();
  };
  const agentByHand = async (page) => {
    await page.route('**/compact', (r) => r.fulfill({ status: 500, json: {} }));
    await page.evaluate((id) => { location.hash = `#/agents/new?from=${id}`; }, CHAT);
    await page.getByRole('button', { name: 'Write it myself' }).click();
  };
  const actionChanged = async (page) => {
    await page.route(`**/api/actions/${ACTION.id}`, (r) => r.fulfill({ json: ACTION }));
    await page.evaluate((id) => { location.hash = `#/actions/${id}`; }, ACTION.id);
    await page.locator('.cedar-act-secret').getByRole('button', { name: 'Remove' }).click();
  };
  const noRecording = async (page) => {
    await page.locator('.cedar-act-stage input[type=file]').setInputFiles({ name: 'a.webm', mimeType: 'video/webm', buffer: Buffer.from('1') });
    await page.locator('.cedar-act-stage .cedar-ag-error').waitFor();
  };
  const answer = (page) => page.fill('.cedar-clarify-own', 'March');
  const sendAnswer = async (page) => {
    await page.route('**/messages', (r) => r.fulfill({ json: { ...turn('completed'), id: CHAT, seq: 2, prompt: 'Which month? March' } }));
    await answer(page);
    await page.click('.cedar-clarify-send');
    await page.getByRole('article', { name: /^You/ }).nth(1).waitFor();
  };
  // Where one can type then: at one of these addresses, or right here.
  const [NEW_CHAT, TODAY_BOX, HERE] = ['/chat/#/', '/today/', 'here'];
  for (const { on, path = `/chat/#/c/${CHAT}`, first = async () => {}, typesIn, ...options } of [
    { on: 'a conversation', typesIn: NEW_CHAT },
    { on: 'a new chat', path: '/chat/#/', typesIn: HERE },
    { on: 'the list of conversations', path: '/chat/#/', first: (page) => page.click('#chats-btn'), typesIn: HERE },
    { on: 'a private chat', isPrivate: true, typesIn: HERE },
    { on: 'a chat with files chosen for it', first: attach, typesIn: HERE },
    { on: 'a chat that shows steps on the screen', events: STEPS, status: 'running', typesIn: HERE },
    { on: 'a chat still being answered', events: WORK, status: 'running', typesIn: NEW_CHAT },
    { on: 'a question being answered', events: QUESTION, status: 'running', first: answer, typesIn: null },
    { on: 'a question just answered', events: QUESTION, status: 'running', first: sendAnswer, typesIn: NEW_CHAT },
    { on: 'the agents, over a chat', first: agents, typesIn: NEW_CHAT },
    { on: 'the agents, over a private chat', isPrivate: true, first: agents, typesIn: `/chat/#/c/${CHAT}` },
    { on: 'a chat with the settings open', first: openSettings, typesIn: null },
    { on: 'a chat behind the setup', setup: true, typesIn: null },
    { on: 'the lock screen', first: lock, typesIn: null },
    { on: 'an empty form', path: '/chat/#/agents/new', typesIn: NEW_CHAT },
    { on: 'a form being filled in', path: '/chat/#/agents/new', first: (page) => page.fill('.cedar-ag-form textarea', 'Every morning'), typesIn: null },
    { on: 'steps to be saved as an action', first: steps, typesIn: null },
    { on: 'an agent Cedar wrote the prompt of', first: agentFromChat, typesIn: null },
    { on: 'an agent Cedar could not write the prompt of', first: agentByHand, typesIn: NEW_CHAT },
    { on: 'a form with a choice made', path: '/chat/#/agents/new', first: (page) => page.selectOption('.cedar-ag-form select', { index: 1 }), typesIn: null },
    { on: 'an action with a password taken out', first: actionChanged, typesIn: null },
    { on: 'a video that shows nothing', path: '/chat/#/actions/new', first: noRecording, typesIn: NEW_CHAT },
    { on: 'a plan with a step taken out', events: PLAN, status: 'running', first: (page) => page.locator('.cedar-plan-remove').first().click(), typesIn: null },
    { on: 'Today', path: '/today/', typesIn: HERE },
    { on: 'a question being answered on Today', path: '/today/', first: (page) => page.fill('#now-list .answer input', 'March'), typesIn: null },
    { on: 'a search on Today', path: '/today/#/q/bank', typesIn: TODAY_BOX },
    { on: 'another day', path: '/today/#2026-01-02', typesIn: TODAY_BOX },
    { on: 'a conversation opened through Today', path: `/today/#/c/${CHAT}`, typesIn: NEW_CHAT },
  ]) {
    const heard = [];
    const page = await open(browser, path, { heard, can: 'SUMMON', ...options });
    const box = page.url().includes('/today/') ? '#ask-input' : '#input';
    await hears(page, heard, ['summon/ready'], on);
    if (await page.isVisible(box)) await page.fill(box, 'a draft');
    await page.evaluate(() => document.activeElement.blur());
    await first(page);
    const at = () => page.evaluate(() => location.pathname + location.hash);
    const [was, draft, focus] = [await at(), await page.inputValue(box), await page.evaluateHandle(() => document.activeElement)];
    page.on('request', (r) => check(r.method() === 'GET', `summoned on ${on}, the page sends ${r.method()} ${r.url()}`));
    // The window comes up, which a page can tell, and the app says why.
    await page.evaluate(() => { document.dispatchEvent(new Event('visibilitychange')); window.dispatchEvent(new Event('cedar-summon')); });
    if (typesIn) await page.keyboard.type('!'); // at once
    await page.waitForTimeout(200);
    if (!typesIn) check(await page.evaluate((e) => e === document.activeElement, focus), `summoned on ${on}, the cursor moves`);
    check(await at() === (typesIn && typesIn !== HERE ? typesIn : was), `summoned on ${on}, the page goes to ${await at()}`);
    const typed = await page.inputValue(box);
    check(typed === draft + (typesIn ? '!' : ''), `summoned on ${on}, the message box has "${typed}"`);
    await close(page);
  }
  // Back on a page, the Mac's web view shows it as it was left, and its scripts don't run again.
  const heard = [];
  const page = await open(browser, '/chat/', { heard, can: 'SUMMON' });
  await page.evaluate(() => window.dispatchEvent(new PageTransitionEvent('pageshow', { persisted: true })));
  await hears(page, heard, ['summon/ready', 'summon/ready'], 'back on a page');
  await close(page);
}

/** What the app answers the setting with: these keys summon Cedar, unless `answer` has it otherwise. */
const saysOfShortcut = (page, keys, answer) => page.evaluate((detail) => window.dispatchEvent(new CustomEvent('cedar-shortcut', { detail })),
  { on: true, keys, heard: true, asked: null, ...answer });

/**
 * The shortcut that summons Cedar has a page of its own in Settings, used here with the keyboard
 * alone, where there is an app that has one. The page asks and the app answers: here, the test does.
 */
async function shortcut(browser) {
  const inList = (page, id) => page.locator(`#settings-nav [data-page="${id}"]`);
  for (const [where, options] of [['a browser', {}], ['an app without a shortcut', { heard: [] }]]) {
    const page = await open(browser, '/chat/', options);
    await openSettings(page);
    await inList(page, 'voice').waitFor();
    check(!await inList(page, 'shortcut').count(), `${where} offers a shortcut to summon Cedar`);
    await close(page);
  }

  const heard = [];
  const page = await open(browser, '/chat/', { heard, can: 'SUMMON', platform: 'MacIntel' });
  const answers = (answer) => saysOfShortcut(page, ['Ctrl', 'Cmd', 'C'], answer);
  await hears(page, heard, ['summon/ready'], 'a page that can be summoned');
  await answers({});
  await openSettings(page);
  // What a screen reader is told: the text of a live region, each time one takes the place of another.
  await page.evaluate(() => {
    window.told = [];
    for (const region of document.querySelectorAll('#shortcut-section [role="status"]')) {
      new MutationObserver(() => { if (region.textContent) window.told.push(region.textContent); }).observe(region, { childList: true, characterData: true, subtree: true });
    }
  });
  /**
   * Does something, and has the app answer what it is asked for with how things stand then. After
   * that the setting `shows` these keys (nothing where it is out of view) and the list of pages
   * `lists` them, it `says` this to a screen reader, and what one can read there is `reads`.
   */
  const step = async (on, act, { asks = [], answer, shows = 'Ctrl+Cmd+C', lists = shows || 'Ctrl+Cmd+C', says = '', reads = says }) => {
    heard.length = 0;
    await act();
    if (!asks.length) await page.waitForTimeout(200);
    await hears(page, heard, asks, on);
    if (answer) await answers(answer);
    const [listed, told] = [await inList(page, 'shortcut').locator('.settings-nav-value').textContent(), await page.evaluate(() => window.told.splice(0).join(' '))];
    check(listed === lists, `${on}: the list of pages has "${listed}", not "${lists}"`);
    check(told === says, `${on}: a screen reader is told "${told}", not "${says}"`);
    if (!shows) return;
    const [keys, status] = [await page.locator('.cedar-summon-keys').innerText(), (await page.locator('#shortcut-section').getByRole('status').allInnerTexts()).join(' ').trim()];
    check(keys === shows, `${on}: the shortcut reads "${keys}", not "${shows}"`);
    check(status === reads, `${on}: the setting says "${status}", not "${reads}"`);
  };
  await step('the settings, on another page', async () => {}, { shows: '' });
  await step('the setting', () => page.getByRole('button', { name: /^Shortcut/ }).press('Enter'), { asks: ['shortcut/show'], answer: {} });
  const notes = (await page.locator('#shortcut-section li').allInnerTexts()).join(' ');
  check(/macOS or another application .* on this Mac\. Another Mac /.test(notes), `on a Mac, the setting notes "${notes}"`);

  // A press doesn't put Cedar away then: it shows, and so does the next.
  const press = () => page.evaluate(() => window.dispatchEvent(new Event('cedar-summon')));
  const HEARD = 'Cedar heard it: the shortcut works.';
  await step('a press', press, { says: HEARD });
  await step('another press', press, { says: 'Cedar heard it 2 times: the shortcut works.' });

  // Other keys: the page says which were pressed, the app whether they will do.
  const change = page.getByRole('button', { name: 'Change the keys' });
  const LISTENS = 'Press the new keys, or Esc to keep the old ones.';
  const listens = async (on, expected) => check(await change.getAttribute('aria-pressed') === String(expected), `${on}: the setting ${expected ? 'no longer waits' : 'still waits'} for keys`);
  const keys = (pressed) => () => page.keyboard.press(pressed);
  const hasFocus = async (button, on) => check(await button.evaluate((e) => e === document.activeElement), `${on}: the focus is not on the button for the keys`);
  /** The app gives these keys (`refused: null`), or says why not. */
  const app = (value, refused = null, names = []) => ({ asked: { value, keys: names, refused }, ...(!refused && { keys: names }) });
  const SAME = 'Nothing changed.';
  await step('changing it', () => change.press('Enter'), { says: LISTENS });
  await listens('changing it', true);
  await step('Esc', keys('Escape'), { says: SAME });
  await listens('Esc', false);
  await hasFocus(change, 'Esc');
  await step('changing it again', () => change.press('Enter'), { says: LISTENS });
  const FEW = 'Hold at least two of Ctrl, Option and Cmd: with fewer, keys write, or belong to the application in front.';
  for (const on of ['keys that write', 'the same keys again']) {
    await step(on, keys('Shift+KeyA'), {
      asks: ['shortcut/keys?value=Shift%2BKeyA'], answer: app('Shift+KeyA', 'few'), says: FEW, reads: `${FEW} ${LISTENS}`,
    });
  }
  const KEY = 'This key can\'t be part of it: take a letter, a digit, a sign, a function key, an arrow or Space.';
  await step('a key that can’t be one', keys('Control+Alt+Enter'), {
    asks: ['shortcut/keys?value=Ctrl%2BOption%2BEnter'], answer: app('Ctrl+Option+Enter', 'key'), says: KEY, reads: `${KEY} ${LISTENS}`,
  });
  const TAKEN = 'Another application has Ctrl+Option+Up to itself.';
  await step('keys another application has', keys('Control+Alt+ArrowUp'), {
    asks: ['shortcut/keys?value=Ctrl%2BOption%2BArrowUp'], answer: app('Ctrl+Option+ArrowUp', 'taken', ['Ctrl', 'Option', 'ArrowUp']), says: TAKEN, reads: `${TAKEN} ${LISTENS}`,
  });
  const CHANGED = 'Changed. Press the new keys to try them.';
  await step('keys that will do', keys('Control+Meta+Digit2'), {
    asks: ['shortcut/keys?value=Ctrl%2BCmd%2BDigit2'], answer: app('Ctrl+Cmd+Digit2', null, ['Ctrl', 'Cmd', 'É']), shows: 'Ctrl+Cmd+É', says: CHANGED,
  });
  await listens('keys that will do', false);
  await step('a click', () => change.click(), { shows: 'Ctrl+Cmd+É', says: LISTENS });
  await step('another click', () => change.click(), { shows: 'Ctrl+Cmd+É', says: SAME });

  // Keys that macOS uses are to be had, once one knows. Tab gets there, and is not taken for them.
  const back = () => page.evaluate(() => window.dispatchEvent(new Event('focus')));
  const anyway = page.getByRole('button', { name: 'Use them anyway' });
  const MACOS = 'macOS uses Ctrl+Option+Space itself, so Cedar may not hear it.';
  const [asks, SPACE] = ['shortcut/keys?value=Ctrl%2BOption%2BSpace', ['Ctrl', 'Option', 'Space']];
  const refused = { ...app('Ctrl+Option+Space', 'macos', SPACE), keys: ['Ctrl', 'Cmd', 'É'] };
  await step('changing it once more', () => change.press('Enter'), { shows: 'Ctrl+Cmd+É', says: LISTENS });
  await step('keys macOS uses', keys('Control+Alt+Space'), { asks: [asks], answer: refused, shows: 'Ctrl+Cmd+É', says: MACOS, reads: `${MACOS} ${LISTENS}` });
  await step('Tab', keys('Tab'), { shows: 'Ctrl+Cmd+É', reads: MACOS });
  await hasFocus(anyway, 'Tab');
  await step('a press of the old keys', press, { shows: 'Ctrl+Cmd+É', says: HEARD });
  await hasFocus(change, 'a press of the old keys');
  await step('changing it after all', () => change.press('Enter'), { shows: 'Ctrl+Cmd+É', says: LISTENS });
  // The app answers in turn: what it says first is about the window that came to the front.
  await step('keys pressed at once', async () => { await back(); await keys('Control+Alt+Space')(); }, { asks: ['shortcut/show', asks], answer: { keys: ['Ctrl', 'Cmd', 'É'] }, shows: 'Ctrl+Cmd+É', reads: LISTENS });
  await step('the answer about them', async () => {}, { answer: refused, shows: 'Ctrl+Cmd+É', says: MACOS, reads: `${MACOS} ${LISTENS}` });
  await keys('Tab')();
  await step('having them anyway', keys('Enter'), { asks: [`${asks}&anyway=1`], answer: app('Ctrl+Option+Space', null, SPACE), shows: 'Ctrl+Option+Space', says: CHANGED });
  await hasFocus(change, 'having them anyway');
  check(!await anyway.count(), 'they are still offered');

  // Off, then on again, when another application has had the keys meanwhile.
  const turn = page.getByRole('switch', { name: 'Summon Cedar' });
  const isOn = async (expected) => check(await turn.getAttribute('aria-checked') === String(expected), `the shortcut is not said to be ${expected ? 'on' : 'off'}`);
  await isOn(true);
  await step('off', () => turn.press('Enter'), { asks: ['shortcut/off'], answer: { on: false, heard: false }, lists: 'Off', says: 'Off. Nothing summons Cedar, and other applications have the keys.' });
  await isOn(false);
  const UNHEARD = 'macOS or another application has Ctrl+Cmd+C to itself, so Cedar doesn\'t hear it. Quit that application and come back here, or choose other keys.';
  await step('on', () => turn.press('Enter'), { asks: ['shortcut/on'], answer: { heard: false }, says: UNHEARD });
  await isOn(true);
  await step('back in Cedar', back, { asks: ['shortcut/show'], answer: {} });
  await step('a press from another application', press, { says: HEARD });
  await step('in front again', back, { asks: ['shortcut/show'], answer: {}, reads: HEARD });

  // Out of view, a press puts Cedar away again. The app hears of each time.
  await step('another page', () => inList(page, 'voice').press('Enter'), { asks: ['shortcut/hide'], shows: '' });
  await step('back in Cedar, on another page', back, { shows: '' });
  await step('the setting again', () => inList(page, 'shortcut').press('Enter'), { asks: ['shortcut/show'], answer: {} });
  await step('back on the page', () => page.evaluate(() => window.dispatchEvent(new PageTransitionEvent('pageshow', { persisted: true }))), { asks: ['shortcut/show', 'summon/ready'], answer: {} });
  for (const colorScheme of ['light', 'dark']) {
    await page.emulateMedia({ colorScheme });
    await scan(page, `${colorScheme} settings, Shortcut`);
  }
  await page.setViewportSize(ZOOMED);
  await fits(page, 'the settings, Shortcut');
  await step('the settings closed', keys('Escape'), { asks: ['shortcut/hide'], shows: '' });

  // The app's menu opens the settings too, over themselves, and may show another page of them.
  await page.setViewportSize(WIDE);
  const menu = (id) => () => page.evaluate((id) => { const b = document.getElementById('settings-btn'); b.dataset.page = id; b.click(); }, id);
  await step('the settings opened from the menu', menu('shortcut'), { asks: ['shortcut/show'], answer: {} });
  await step('and once more', menu('shortcut'), {});
  await step('on another page', menu('model'), { asks: ['shortcut/hide'], shows: '' });
  await step('on this one again', menu('shortcut'), { asks: ['shortcut/show'], answer: {} });
  await step('the lock screen', () => lock(page), { asks: ['shortcut/hide'], shows: '' });
  await close(page);
}

/**
 * On Windows the setting calls the keys what they are called there, in every language, and says
 * nothing of a Mac. Keys that write something on one of the person's keyboards are to be had, once
 * one knows.
 */
async function shortcutOnWindows(browser) {
  const inSetting = async (locale) => {
    const heard = [];
    const page = await open(browser, '/chat/', { heard, can: 'SUMMON', platform: 'Win32', locale });
    await openSettings(page);
    await page.click('#settings-nav [data-page="shortcut"]');
    await hears(page, heard, ['summon/ready', 'shortcut/show'], `the setting on Windows, ${locale}`);
    /** The app says how things stand; the setting `reads` this among the rest. */
    const answers = async (answer, reads) => {
      await saysOfShortcut(page, ['Win', 'Alt', 'C'], answer);
      const text = await page.locator('#shortcut-section').innerText();
      check(text.includes(reads), `on Windows, ${locale}: the setting has no "${reads}" but "${text}"`);
      check(!/\bmac|\boption\b|\bcmd\b|summon\./i.test(text), `on Windows, ${locale}: the setting says "${text}"`);
    };
    return { page, heard, answers };
  };
  const refused = (why, keys = []) => ({ asked: { value: 'Ctrl+Option+KeyC', keys, refused: why } });
  for (const [locale, all, few] of [
    ['en-US', 'Win+Ctrl+Alt+Shift+Space', 'Ctrl, Alt and Win'],
    ['de-DE', 'Win+Strg+Alt+Umschalt+Leertaste', 'Strg, Alt und Win'],
    ['es-ES', 'Win+Ctrl+Alt+Mayús+Espacio', 'Ctrl, Alt y Win'],
    ['fr-FR', 'Win+Ctrl+Alt+Maj+Espace', 'Ctrl, Alt et Win'],
  ]) {
    const { page, answers } = await inSetting(locale);
    const keys = ['Win', 'Ctrl', 'Alt', 'Shift', 'Space'];
    await answers({ keys }, all);
    await answers({}, ' PC');
    await answers({ heard: false }, 'Windows');
    await answers(refused('few'), few);
    for (const why of ['writes', 'taken']) await answers(refused(why, keys), all);
    await close(page);
  }

  const { page, heard, answers } = await inSetting('en-US');
  const change = page.getByRole('button', { name: 'Change the keys' });
  const presses = async (on, act, asks) => {
    heard.length = 0;
    await act();
    await hears(page, heard, asks, `on Windows, ${on}`);
  };
  await change.press('Enter');
  await presses('keys held as on a Mac', () => page.keyboard.press('Alt+Meta+KeyK'), ['shortcut/keys?value=Option%2BCmd%2BKeyK']);
  await answers(refused('taken', ['Win', 'Alt', 'K']), 'Windows or another application has Win+Alt+K to itself.');
  // Ctrl and Alt together are AltGr where that writes: a browser tells of neither then. The key
  // before them is the one the app presses for Windows when it hears the shortcut.
  await presses('keys that write', () => change.evaluate((button) => {
    for (const [key, code] of [['Unidentified', ''], ['AltGraph', 'AltRight'], ['ć', 'KeyC']]) button.dispatchEvent(new KeyboardEvent('keydown', { key, code, modifierAltGraph: true, cancelable: true }));
  }), ['shortcut/keys?value=Ctrl%2BOption%2BKeyC']);
  await answers(refused('writes', ['Ctrl', 'Alt', 'C']), 'On one of your keyboards, Ctrl+Alt+C writes a character, which you could no longer type.');
  await presses('having them anyway', () => page.getByRole('button', { name: 'Use them anyway' }).press('Enter'), ['shortcut/keys?value=Ctrl%2BOption%2BKeyC&anyway=1']);
  await close(page);
}

/** Nothing on a page zoomed to 400% is beyond its edge. */
async function fits(page, what) {
  const off = await page.evaluate(() => [...document.querySelectorAll('button, a, input, textarea')]
    .filter((e) => e.checkVisibility({ visibilityProperty: true }) && e.getBoundingClientRect().right > innerWidth + 1 && !e.closest('.sr')).map((e) => e.id || e.className || e.textContent));
  const width = await page.evaluate(() => document.documentElement.scrollWidth);
  check(width <= ZOOMED.width && !off.length, `${what} at 400%: ${width}px wide, off the page: ${off.join(', ')}`);
}

async function zoomed(browser) {
  for (const path of ['/chat/', `/chat/#/c/${CHAT}`, '/chat/#/agents', '/chat/#/knows', '/chat/#/actions', '/today/']) {
    const page = await open(browser, path, { viewport: ZOOMED });
    await fits(page, path);
    await page.context().close();
  }
}

(async () => {
  // With Chromium's fake microphone, which beeps, and without its question whether a page may use it.
  const browser = await chromium.launch({ args: ['--use-fake-device-for-media-stream', '--use-fake-ui-for-media-stream'] });
  await Promise.all([pages(browser, 'light'), pages(browser, 'dark'), settings(browser, 'light'), settings(browser, 'dark'), tools(browser), attachments(browser, 'light'), attachments(browser, 'dark'), announcements(browser), keyboard(browser), formatting(browser), askingTheApp(browser), summoned(browser), shortcut(browser), shortcutOnWindows(browser), zoomed(browser)]);
  await microphone(browser); // by itself: it records as time goes by
  await browser.close();
  if (problems.length) {
    console.error(`${problems.length} accessibility problem(s):\n`);
    for (const p of problems) console.error(`  ${p}`);
    process.exit(1);
  }
  console.log(`accessibility ok: ${checks} checks`);
})().catch((e) => { console.error(problems.map((p) => `  ${p}`).join('\n')); console.error(e); process.exit(1); });
