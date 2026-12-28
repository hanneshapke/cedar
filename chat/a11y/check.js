#!/usr/bin/env node
// Check that the web chat can be used with a keyboard and a screen reader (ACCESSIBILITY.md): axe
// over every page in light and dark, and what axe can't see: that an answer is announced, that
// focus stays in the drawer, that nothing falls off a page zoomed to 400%, and that a double-click
// on the microphone leaves none open.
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

/** A page whose conversation is the made-up one, with these events; without a last event the run goes on. */
async function open(browser, path, { events = [...WORK, DONE], status = 'completed', setup = false, voice = false, ...options } = {}) {
  const context = await browser.newContext({ viewport: WIDE, serviceWorkers: 'block', locale: 'en-US', ...options });
  const page = await context.newPage();
  page.setDefaultTimeout(8000);
  page.on('pageerror', (e) => problems.push(`${path}: ${e.message}`));
  await page.route('**/api/conversations', (r) => (r.request().method() === 'GET' ? r.fulfill({ json: { conversations: [conversation] } }) : r.continue()));
  await page.route(`**/api/conversations/${CHAT}`, (r) => r.fulfill({ json: { conversation, turns: [turn(status)], followups: [], limitations: [], agent: null } }));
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
  // Without a model every page leads to the setup, which is checked by itself.
  if (!setup) await page.route('**/api/models', (r) => r.fulfill({ json: { models: [MODEL], selection: true } }));
  await page.goto(URL + path);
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
  await Promise.all([pages(browser, 'light'), pages(browser, 'dark'), settings(browser, 'light'), settings(browser, 'dark'), announcements(browser), keyboard(browser), zoomed(browser)]);
  await microphone(browser); // by itself: it records as time goes by
  await browser.close();
  if (problems.length) {
    console.error(`${problems.length} accessibility problem(s):\n`);
    for (const p of problems) console.error(`  ${p}`);
    process.exit(1);
  }
  console.log(`accessibility ok: ${checks} checks`);
})().catch((e) => { console.error(problems.map((p) => `  ${p}`).join('\n')); console.error(e); process.exit(1); });
