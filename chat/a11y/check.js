#!/usr/bin/env node
// Check that the web chat can be used with a keyboard and a screen reader (ACCESSIBILITY.md): axe
// over every page in light and dark, and what axe can't see: that an answer is announced, that
// focus stays in the drawer, that code and quotes show in what is written, that the tools chosen are
// the ones saved, that nothing falls off a page zoomed to 400%, and that a double-click on the
// microphone leaves none open.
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
const DONE = ['run.completed', { final_text: 'done', stop_reason: 'end_turn' }];
const SAID = 'What I said';

/**
 * A page whose conversation is the made-up one, with these events; without a last event the run goes on.
 * With `heard`, a list, the page is in the Cedar app, and the list gets what it asks the app for.
 * With `hangs`, a picture on the page never comes.
 */
async function open(browser, path, { events = [...WORK, DONE], status = 'completed', prompt, setup = false, voice = false, heard = null, hangs = false, ...options } = {}) {
  const context = await browser.newContext({ viewport: WIDE, serviceWorkers: 'block', locale: 'en-US', ...options });
  const page = await context.newPage();
  page.setDefaultTimeout(8000);
  page.on('pageerror', (e) => problems.push(`${path}: ${e.message}`));
  await page.route('**/api/conversations', (r) => (r.request().method() === 'GET' ? r.fulfill({ json: { conversations: [conversation] } }) : r.continue()));
  await page.route(`**/api/conversations/${CHAT}`, (r) => r.fulfill({ json: { conversation, turns: [{ ...turn(status), ...(prompt && { prompt }) }], followups: [], limitations: [], agent: null } }));
  await page.route('**/api/timeline?*', (r) => r.fulfill({ json: TODAY }));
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
    await page.addInitScript(() => { window.__CEDAR_DESKTOP_APP__ = window.__CEDAR_DESKTOP_GUIDE__ = true; });
    await page.route('**/api/settings', async (r) => {
      const response = await r.fetch();
      const json = await response.json();
      return r.fulfill({ response, json: { ...json, defaults: { ...json.defaults, guide: true } } });
    });
  }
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
  await page.click('#more-btn'); // Settings is in the More menu
  await page.click('#settings-btn');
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
  const heard = [];
  const page = await open(browser, '/chat/', { heard, hangs: true });
  await page.waitForTimeout(1000);
  check(!heard.length, `the app hears "${heard.join(', ')}" from a page that is still loading`);
  await page.evaluate(() => {
    cedarUpdate.fromApp({ available: true, version: '2.0.0', current: '1.0.0' });
    document.querySelector('.cedar-update-close').click();
  });
  await hears(page, heard, ['update/dismiss', 'guide/displays'], 'a page that never finishes loading');
  await page.context().close();
}

async function zoomed(browser) {
  for (const path of ['/chat/', `/chat/#/c/${CHAT}`, '/chat/#/agents', '/chat/#/knows', '/chat/#/actions', '/today/']) {
    const page = await open(browser, path, { viewport: ZOOMED });
    const off = await page.evaluate(() => [...document.querySelectorAll('button, a, input, textarea')]
      .filter((e) => e.checkVisibility({ visibilityProperty: true }) && e.getBoundingClientRect().right > innerWidth + 1 && !e.closest('.sr')).map((e) => e.id || e.className || e.textContent));
    const width = await page.evaluate(() => document.documentElement.scrollWidth);
    check(width <= ZOOMED.width && !off.length, `${path} at 400%: ${width}px wide, off the page: ${off.join(', ')}`);
    await page.context().close();
  }
}

(async () => {
  // With Chromium's fake microphone, which beeps, and without its question whether a page may use it.
  const browser = await chromium.launch({ args: ['--use-fake-device-for-media-stream', '--use-fake-ui-for-media-stream'] });
  await Promise.all([pages(browser, 'light'), pages(browser, 'dark'), settings(browser, 'light'), settings(browser, 'dark'), tools(browser), attachments(browser, 'light'), attachments(browser, 'dark'), announcements(browser), keyboard(browser), formatting(browser), askingTheApp(browser), zoomed(browser)]);
  await microphone(browser); // by itself: it records as time goes by
  await browser.close();
  if (problems.length) {
    console.error(`${problems.length} accessibility problem(s):\n`);
    for (const p of problems) console.error(`  ${p}`);
    process.exit(1);
  }
  console.log(`accessibility ok: ${checks} checks`);
})().catch((e) => { console.error(problems.map((p) => `  ${p}`).join('\n')); console.error(e); process.exit(1); });
