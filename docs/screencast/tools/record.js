// Records the Cedar intro screencast: drives the chat UI in headless Chromium, captures 1920x1080
// frames with their timestamps, and writes frames/, frames.txt (for ffmpeg's concat demuxer) and
// timeline.json (when each scene of narration.json starts and ends).
//
//   node record.js <out-dir> [lang] [audio-dir]
//
// The stack must be running fresh, with the scripted model in the same language (see start.sh).
// lang is en (default), de, fr or es: the chat is switched to it, and what is typed and shown
// comes from content.py. With audio-dir (the clips voice.sh made), each scene lasts as long as
// its clip; without, as long as its narration is estimated to take. Nothing here finds an element
// by its English label, so the same steps work in every language. REHEARSE=1 goes through the
// scenes without waiting for the narration, to see in a few minutes that every step still works.
const { chromium } = require('playwright');
const fs = require('fs');
const path = require('path');

const OUT = path.resolve(process.argv[2] || 'take');
const URL = process.env.CHAT_URL || 'http://127.0.0.1:3000';
const W = 1440, H = 810, SCALE = 4 / 3;         // 1920x1080 frames
const WPS = 2.45, PAD = 1.2;                   // narration pace (words a second) and air after it
const CPS = 13.5;                              // the same pace in characters, for the translations
const LANG = process.argv[3] || 'en';
const AUDIO = process.argv[4] ? path.resolve(process.argv[4]) : null;
const { execFileSync } = require('child_process');
const C = JSON.parse(execFileSync('python3', [path.join(__dirname, 'content.py'), LANG], { encoding: 'utf8' }));
const NARRATION = JSON.parse(fs.readFileSync(path.join(__dirname, 'narration.json'), 'utf8'));
if (LANG !== 'en') {
  const texts = JSON.parse(fs.readFileSync(path.join(__dirname, `narration.${LANG}.json`), 'utf8'));
  for (const s of NARRATION) s.text = texts[s.id];
}
// How long a scene must last: its clip if there is one, else the narration at the usual pace.
function sceneSeconds(index, n) {
  if (process.env.REHEARSE) return 0;
  if (AUDIO) {
    const clip = ['mp3', 'wav'].map(x => path.join(AUDIO, `${String(index + 1).padStart(2, '0')}-${n.id}.${x}`)).find(f => fs.existsSync(f));
    if (clip) return parseFloat(execFileSync('ffprobe', ['-v', 'error', '-show_entries', 'format=duration', '-of', 'csv=p=0', clip], { encoding: 'utf8' })) + 0.4 + 0.8;
  }
  return (LANG === 'en' ? n.text.split(/\s+/).length / WPS : n.text.length / CPS) + PAD;
}

const sleep = ms => new Promise(r => setTimeout(r, ms));
const DOCS = path.resolve(__dirname, '../..');
const MARK = fs.readFileSync(path.join(DOCS, 'assets/cedar-mark.svg'), 'utf8');
const PASSWORD = 'correct horse battery staple';   // the film's own; the databases go with the take

function card(body) {
  return `<!doctype html><meta charset="utf-8"><link rel="stylesheet" href="/fonts/fonts.css"><style>
    html,body{height:100%;margin:0;background:#f7f6f3;color:#0f1413;font-family:'Instrument Sans',sans-serif;-webkit-font-smoothing:antialiased}
    body{display:flex;flex-direction:column;align-items:center;justify-content:center;text-align:center}
    .lock{display:flex;align-items:center;gap:18px;font-weight:600;font-size:54px;letter-spacing:-.02em;margin-bottom:44px}
    .lock svg{width:76px;height:76px}
    h1{font-weight:500;font-size:76px;line-height:1.04;letter-spacing:-.035em;margin:0 0 28px}
    p{font-size:25px;line-height:1.5;color:#5b615f;margin:0;max-width:760px}
    .row{display:flex;gap:12px;margin-top:40px;flex-wrap:wrap;justify-content:center}
    .chip{font-size:19px;padding:9px 18px;border-radius:4px;background:#fff;color:#0f1413}
    .url{margin-top:44px;font-family:"JetBrains Mono",monospace;font-size:21px;color:#0f1413}
    body>*{opacity:0;transform:translateY(10px);animation:in .7s ease forwards}
    body>*:nth-child(2){animation-delay:.25s} body>*:nth-child(3){animation-delay:.5s}
    body>*:nth-child(4){animation-delay:.75s} body>*:nth-child(5){animation-delay:1s}
    @keyframes in{to{opacity:1;transform:none}}
  </style>${body}`;
}
const CARDS = {
  title: card(`<div class="lock">${MARK}<span>Cedar</span></div><h1>${C.card_title}</h1>
    <p>${C.card_sub}</p>`),
  outro: card(`<div class="lock">${MARK}<span>Cedar</span></div><h1>${C.card_title}</h1>
    <div class="row"><span class="chip">Mac</span><span class="chip">Windows</span><span class="chip">Linux</span><span class="chip">iPhone</span><span class="chip">Android</span></div>
    <div class="url">github.com/hanneshapke/cedar</div><p style="font-size:19px;margin-top:14px">${C.card_free}</p>`),
};

// A cursor the capture can see: headless Chromium draws none. It sits in the top layer (a
// popover) and is re-shown whenever a dialog opens, so modal dialogs don't cover it.
const CURSOR = () => {
  if (window.__cur || location.pathname.startsWith('/__card')) return;
  const make = () => {
    const c = document.createElement('div');
    c.id = '__cur';
    c.setAttribute('popover', 'manual');
    c.style.cssText = 'position:fixed;inset:auto;left:0;top:0;margin:0;padding:0;border:0;background:none;overflow:visible;width:0;height:0;pointer-events:none;z-index:2147483647;transition:transform .12s';
    c.innerHTML = '<svg width="26" height="26" viewBox="0 0 24 24" style="position:absolute;left:-3px;top:-2px;filter:drop-shadow(0 1px 2px rgba(0,0,0,.35))"><path d="M4 2l15.5 9.2-6.6 1.5 4 7.3-2.8 1.5-4-7.3L5 19z" fill="#1c1b19" stroke="#fff" stroke-width="1.4" stroke-linejoin="round"/></svg><i style="position:absolute;left:-18px;top:-18px;width:36px;height:36px;border-radius:50%;background:rgba(255,122,26,.4);transform:scale(0);transition:transform .25s,opacity .35s;opacity:0"></i>';
    document.documentElement.append(c);
    const place = () => { c.style.left = (window.__cx ?? -50) + 'px'; c.style.top = (window.__cy ?? -50) + 'px'; };
    const raise = () => { try { c.hidePopover(); } catch {} try { c.showPopover(); } catch {} place(); };
    raise();
    addEventListener('mousemove', e => { window.__cx = e.clientX; window.__cy = e.clientY; place(); }, true);
    addEventListener('mousedown', () => { const i = c.querySelector('i'); i.style.transition = 'none'; i.style.transform = 'scale(.3)'; i.style.opacity = '1'; requestAnimationFrame(() => { i.style.transition = ''; i.style.transform = 'scale(1)'; i.style.opacity = '0'; }); }, true);
    let open = 0;
    setInterval(() => { const n = document.querySelectorAll('dialog[open], [popover]:popover-open:not(#__cur)').length; if (n !== open) { open = n; raise(); } }, 60);
    window.__cur = c;
  };
  if (document.documentElement && document.body) make(); else addEventListener('DOMContentLoaded', make);
};

(async () => {
  fs.rmSync(OUT, { recursive: true, force: true });
  fs.mkdirSync(path.join(OUT, 'frames'), { recursive: true });
  const browser = await chromium.launch();
  const ctx = await browser.newContext({ viewport: { width: W, height: H }, locale: C.locale, timezoneId: 'Europe/Berlin' });
  const page = await ctx.newPage();
  page.setDefaultTimeout(15000);
  page.on('console', m => m.type() === 'error' && console.log('  console error:', m.text().slice(0, 160)));
  await page.addInitScript(CURSOR);
  await page.route('**/__card/*', r => r.fulfill({ contentType: 'text/html', body: CARDS[r.request().url().split('/').pop()] }));
  // The landing page's own files, for the scene a headless browser can't film (15, On my screen)
  await page.route('**/__docs/**', r => {
    const file = path.join(DOCS, decodeURIComponent(new globalThis.URL(r.request().url()).pathname.split('/__docs/')[1]));
    return file.startsWith(DOCS + path.sep) && fs.existsSync(file) ? r.fulfill({ path: file }) : r.fulfill({ status: 404, body: '' });
  });
  const cdp = await ctx.newCDPSession(page);

  // --- capture -----------------------------------------------------------------------------
  const frames = [];
  let recording = true, t0 = null, hold = false;
  const now = () => (t0 === null ? 0 : (Date.now() - t0) / 1000);
  const captureLoop = async () => {
    while (recording) {
      try {
        const at = Date.now();
        if (hold) { await sleep(20); continue; }
        // A capture that is pending when the page navigates never answers, hence the race.
        const shot = cdp.send('Page.captureScreenshot', { format: 'jpeg', quality: 95, optimizeForSpeed: true, clip: { x: 0, y: 0, width: W, height: H, scale: SCALE } });
        shot.catch(() => {});
        const res = await Promise.race([shot, sleep(1500).then(() => null)]);
        if (!res) continue;
        const { data } = res;
        if (t0 === null) t0 = at;
        const name = `frames/${String(frames.length).padStart(5, '0')}.jpg`;
        fs.writeFileSync(path.join(OUT, name), Buffer.from(data, 'base64'));
        frames.push({ t: (at - t0) / 1000, name });
      } catch (e) { await sleep(30); }
    }
  };
  let capture;

  // --- helpers -----------------------------------------------------------------------------
  let mx = W / 2, my = H / 2;
  const loc = t => (typeof t === 'string' ? page.locator(t).first() : t);
  async function glide(x, y, ms) {
    const d = Math.hypot(x - mx, y - my);
    ms = ms ?? Math.min(900, 260 + d * 0.9);
    const n = Math.max(6, Math.round(ms / 22)), sx = mx, sy = my;
    for (let i = 1; i <= n; i++) {
      const k = i / n, e = k < .5 ? 2 * k * k : 1 - Math.pow(-2 * k + 2, 2) / 2;
      await page.mouse.move(sx + (x - sx) * e, sy + (y - sy) * e);
      await sleep(16);
    }
    mx = x; my = y;
  }
  async function point(target, { dx = 0, dy = 0, at, wait } = {}) {   // wait: ms to wait for an optional target
    const l = loc(target);
    await l.waitFor({ state: 'visible', ...(wait ? { timeout: wait } : {}) });
    await l.scrollIntoViewIfNeeded().catch(() => {});
    await sleep(120);
    const b = await l.boundingBox();
    const x = at ? b.x + b.width * at[0] : b.x + b.width / 2 + dx, y = at ? b.y + b.height * at[1] : b.y + b.height / 2 + dy;
    await glide(x, y);
  }
  async function click(target, opts) {
    await point(target, opts);
    await sleep(180);
    await page.mouse.down(); await sleep(60); await page.mouse.up();
    await sleep(350);
  }
  async function type(text, delay = 26) { await page.keyboard.type(text, { delay }); }
  async function wheel(target, dy, ms = 900) {
    await point(target);
    const n = Math.round(ms / 30);
    for (let i = 0; i < n; i++) { await page.mouse.wheel(0, dy / n); await sleep(30); }
  }
  const visible = async sel => page.locator(sel).first().isVisible().catch(() => false);

  // --- scenes ------------------------------------------------------------------------------
  const timeline = [];
  let cur = null;
  async function scene(id) {
    if (cur) {
      const need = cur.min - (now() - cur.start);
      if (need > 0) await sleep(need * 1000);
      cur.end = now();
      console.log(`${cur.id.padEnd(10)} ${cur.start.toFixed(1).padStart(6)} → ${cur.end.toFixed(1).padStart(6)}  (narration needs ${cur.min.toFixed(1)}s, action took ${(cur.action).toFixed(1)}s)`);
    }
    if (!id) return;
    const index = NARRATION.findIndex(s => s.id === id);
    cur = { id, start: now(), min: sceneSeconds(index, NARRATION[index]) };
    timeline.push(cur);
  }
  const acted = () => { cur.action = now() - cur.start; };
  const until = async frac => { const need = cur.min * frac - (now() - cur.start); if (need > 0) await sleep(need * 1000); };

  // 1. Title card
  console.log('opening title card');
  await page.goto(`${URL}/__card/title`);
  capture = captureLoop();
  await sleep(400);
  await scene('title'); acted();

  // 2. First start: what is kept where, before anything is set up
  await scene('first-run');
  hold = true; await sleep(150);
  await page.goto(URL + '/');
  hold = false;
  const setup = sel => page.locator(`.cedar-setup-body ${sel}`);
  await setup('.cedar-setup-points').waitFor();
  await page.mouse.move(mx, my);
  await sleep(1200);
  const promises = setup('.cedar-setup-points > li');
  for (let i = 0; i < await promises.count(); i++) { await point(promises.nth(i), { at: [0.25, 0.4] }); await until(0.3 + 0.22 * (i + 1)); }
  await point(setup('.cedar-setup-btn.primary')); acted();
  await until(1);

  // 3. The model: Cedar looks for a server on its computer and finds vLLM; the other ways
  await scene('models');
  await click(setup('.cedar-setup-btn.primary'));            // Set up Cedar
  await setup('.cedar-setup-model').waitFor({ timeout: 20000 });
  await sleep(700);
  await point(setup('.cedar-setup-model'), { at: [0.2, 0.5] });
  await until(0.45);
  await click(setup('.cedar-setup-actions .cedar-setup-link'));   // Use something else
  await setup('.cedar-setup-card').first().waitFor();
  await sleep(400);
  const ways = setup('.cedar-setup-card');
  for (let i = 0; i < await ways.count(); i++) { await point(ways.nth(i), { at: [0.3, 0.4] }); await sleep(600); }
  await until(0.8);
  await click(setup('.cedar-setup-actions .cedar-setup-link'));   // Back to vLLM
  await setup('.cedar-setup-model').waitFor();
  await point(setup('.cedar-setup-btn.primary')); acted();
  await until(1);

  // 4. Encryption: a password, and the recovery key, shown once
  await scene('encrypt');
  await click(setup('.cedar-setup-btn.primary'));            // Use this model
  const passwords = setup('input[type=password]');
  await passwords.first().waitFor({ timeout: 20000 });
  await until(0.18);
  await click(passwords.nth(0)); await type(PASSWORD, 45);
  await click(passwords.nth(1)); await type(PASSWORD, 30);
  await until(0.42);
  await click(setup('.cedar-setup-btn.primary'));            // Encrypt with this password
  await setup('.cedar-lock-key').waitFor({ timeout: 60000 });
  await point(setup('.cedar-lock-key'), { at: [0.3, 0.5] });
  await setup('.cedar-setup-btn.primary:not([disabled])').waitFor({ timeout: 120000 });   // both servers are back, encrypted
  await point(setup('.cedar-setup-btn.primary')); acted();
  await until(1);

  // 5. Locked, and opened again
  await scene('lock');
  await click(setup('.cedar-setup-btn.primary'));            // I have saved it
  await setup('.cedar-setup-check').waitFor();
  await click(setup('.cedar-setup-actions .cedar-setup-link'));   // Skip the first task
  await page.locator('#input').waitFor();
  await click('#more-btn');   // Settings is in the More menu
  await click('#settings-btn');
  await click(page.locator('.settings-nav-item[data-page="security"]'));
  await click('.settings-page[data-page="security"] button.primary');   // Lock now
  await click('.cedar-confirm button.primary');
  await page.locator('dialog.cedar-lock input').waitFor({ timeout: 30000 });
  await sleep(1200);
  await until(0.5);
  await click('dialog.cedar-lock input'); await type(PASSWORD, 45);
  await until(0.68);
  await click('dialog.cedar-lock button.primary');
  await page.locator('dialog.cedar-lock').waitFor({ state: 'detached', timeout: 60000 });
  await page.locator('#input').waitFor();
  await sleep(800); acted();
  await until(1);

  const nav = id => page.locator(`.settings-nav-item[data-page="${id}"]`);   // tools, memory, server (the models), ...

  // 6. The task: a file and a request
  await scene('task');
  await sleep(600);
  const chooser = page.waitForEvent('filechooser');
  await click('.cedar-attach-btn');
  await (await chooser).setFiles(path.join(__dirname, C.csv));
  await sleep(900);
  await click('#input');
  await type(C.prompt, 30);
  await sleep(700); acted();
  await until(1);
  await click('#send');

  // 7. The plan
  await scene('plan');
  await page.locator('.cedar-plan-start').waitFor();
  await sleep(1400);
  const steps = page.locator('.cedar-plan-remove');
  await point(steps.nth(1), { dx: -200 }); await sleep(900);
  await point(steps.nth(3)); await sleep(900);
  await point('.cedar-plan-add'); await sleep(900);
  await point('.cedar-plan-start'); acted();
  await until(1);
  await click('.cedar-plan-start');

  // 8. The work, as it happens
  await scene('work');
  await glide(1010, 330);
  await page.locator('article.card.trace').first().waitFor({ timeout: 60000 });
  await sleep(1500);
  await page.locator('article.card.doc').first().waitFor({ timeout: 60000 });
  await page.locator('.status.live').waitFor({ state: 'detached', timeout: 60000 }).catch(() => {});
  await page.locator('#agent-btn:not([hidden])').waitFor({ state: 'attached', timeout: 60000 }).catch(() => {});
  await sleep(1200);
  // open the Python step: what ran, and what it printed
  await click(page.locator('.work-sum').first());
  await sleep(500);
  await click(page.locator('article.card.trace .card-head').first());
  await sleep(1200);
  acted();
  await until(1);

  // 9. The result: the chart, the document, the answer
  await scene('result');
  await click(page.locator('article.card.trace .card-head').first());
  const stageTop = async l => (await l.boundingBox()).y - (await page.locator('#stage').boundingBox()).y;
  const widget = page.locator('article.card.widget').first();
  await wheel('#stage', (await stageTop(widget)) - 40, 700);
  const svg = widget.locator('svg:has(rect)').last();
  for (const fx of [0.16, 0.5, 0.68, 0.77]) { await point(svg, { at: [fx, 0.45] }); await sleep(1100); }
  await until(0.38);
  const doc = page.locator('article.card.doc').first();
  await wheel('#stage', (await stageTop(doc)) - 30, 900);
  await sleep(1200);
  await wheel('#stage', 760, 2600);
  await until(0.8);
  await glide(230, 470);
  for (let i = 0; i < 40; i++) { await page.mouse.wheel(0, 45); await sleep(30); }
  await point('.enc-note', { at: [0.5, 0.5], wait: 2000 }).catch(() => {});   // Stored encrypted
  acted();
  await until(1);

  // 10. A follow-up that needs an OK
  await scene('approval');
  await click('#input');
  await type(C.prompt_delete, 30);
  await sleep(400);
  await click('#send');
  await page.locator('.cedar-approval-btn.primary').waitFor({ timeout: 60000 });
  await sleep(900);
  await point('.cedar-approval-btn.primary');
  await until(0.72);
  await click('.cedar-approval-btn.primary');
  await page.getByText(C.done_delete.split('. ')[1].slice(0, 30)).first().waitFor({ timeout: 60000 });
  await sleep(800); acted();
  await until(1);

  // 11. Memory
  await scene('memory');
  await click('#input');
  await type(C.prompt_remember, 28);
  await sleep(300);
  await click('#send');
  await page.getByText(C.noted.split('.')[0] + '.').first().waitFor({ timeout: 60000 });
  await sleep(1500);
  await click('#more-btn');
  await click('#knows-btn');                                 // What Cedar knows
  await sleep(1200);
  const kept = page.locator('.cedar-knows-page .cedar-set-integration-side:visible:has(button:nth-child(3))').first().locator('button');   // Pin, Archive, Remove
  for (let i = 0; i < 3; i++) { await point(kept.nth(i)); await sleep(650); }
  acted();
  await until(1);

  // 12. What goes out: a switch each, and the list of requests
  await scene('outside');
  await click('.cedar-ag-back:visible');
  await click('#more-btn');   // Settings is in the More menu
  await click('#settings-btn');
  await click(nav('tools'));
  await sleep(700);
  const rows = page.locator('dialog[open] .cedar-set-row:visible');   // web search, web pages, weather, maps, recipes, transit, flights, stocks, ...
  for (const i of [1, 2]) { await point(rows.nth(i).locator('.cedar-set-row-name')); await sleep(400); }
  await click(rows.nth(3).locator('.cedar-set-switch'));     // Maps, off
  await click('#settings-save');
  await sleep(500);
  await until(0.45);
  await click(nav('egress'));
  await sleep(900);
  await point('.settings-page[data-page="egress"]', { at: [0.3, 0.45] }); acted();
  await until(1);
  await click('#settings-close');

  // 13. An agent from the conversation
  await scene('agent');
  await sleep(500);
  // "Back to chat" may have led to the start page, where the More menu offers no agent
  if (await page.locator('#agent-btn').evaluate(b => b.hidden).catch(() => true)) await click('.home-conv');
  await click('#more-btn');
  await click('#agent-btn');
  const name = page.locator('.cedar-ag-form input[type=text]').first();
  await name.waitFor();
  await page.waitForFunction(() => { const t = document.querySelector('.cedar-ag-form textarea'); return t && t.value.length > 40; }, null, { timeout: 60000 });
  await sleep(900);
  await click(name);
  await page.keyboard.press('Control+A');
  await type(C.agent_name, 40);
  await point('.cedar-ag-form textarea', { at: [0.5, 0.3] });
  await until(0.42);
  const starts = v => `.cedar-ag-pick:has(input[value="${v}"]) b`;
  await point(starts('condition')); await sleep(400);
  await point(starts('schedule')); await sleep(500);
  const often = page.locator('.cedar-ag-set select').first();
  await often.scrollIntoViewIfNeeded();
  await point(often); await sleep(300);
  await often.selectOption('monthly');
  await sleep(600);
  const set = page.locator('.cedar-ag-set').first();
  await click(set.locator('input[type=number]').first());
  await page.keyboard.press('Control+A'); await type('1', 60);
  await click(set.locator('input[type=time]').first(), { at: [0.12, 0.5] });
  await set.locator('input[type=time]').first().fill('08:00');   // typed, it would keep the PM of a 12-hour clock
  await sleep(400);
  const holdBox = page.locator('.cedar-ag-form label:has(input[type=checkbox]:checked)').locator('visible=true').first();
  if (await holdBox.count()) { await holdBox.scrollIntoViewIfNeeded(); await point(holdBox, { at: [0.25, 0.5] }); await sleep(900); }
  const create = page.locator('.cedar-ag-form button.primary').last();
  await create.scrollIntoViewIfNeeded();
  await until(0.85);
  await click(create);
  await sleep(1600); acted();
  await until(1);

  // 14. Today: the day as a river, an outcome, and an ask with a When
  await scene('today');
  await click('.cedar-ag-back:visible');        // back to the conversation,
  await sleep(500);
  await click('#new-chat');                      // to the start page,
  await sleep(700);
  await click('#home-recents-wrap a[href="/today/"]');   // and on to Today
  await page.locator('#earlier li.row a.what-title').first().waitFor({ timeout: 20000 });
  await sleep(1200);
  await point('#ahead li.row', { dx: -120, wait: 2000 }).catch(() => {});   // optional: a short wait, so the scene never stalls
  await sleep(700);
  await point('#earlier li.row a.what-title');
  await until(0.14);
  await click('#earlier li.row a.what-title');
  await page.locator('#outcome .outcome-head').waitFor();
  await sleep(1000);
  await wheel('#outcome', 520, 1300);
  await sleep(500);
  await until(0.46);
  await click('#outcome a.back');
  await page.locator('#ask-input').waitFor({ state: 'visible' });
  await sleep(500);
  cur.ask = now() - cur.start;                   // where loop.py finds its last part
  await click('#ask-input');
  await type(C.today_ask, 20);
  await sleep(300);
  await click('#when label:has(input[value="every"])');
  await sleep(400);
  const often2 = page.locator('#every-frequency');
  await point(often2); await sleep(300);
  await often2.selectOption('weekdays');
  await sleep(500);
  await point('#every-time'); await sleep(500);
  await until(0.8);
  await click('#ask-send');
  await page.locator('#ahead li.row').nth(1).waitFor({ timeout: 4000 }).catch(() => {});
  await sleep(600);
  await point('#ahead li.row >> nth=-1', { dx: -100, wait: 2000 }).catch(() => {});
  await sleep(1200); acted();
  await until(1);

  // 15. On my screen: the picture on the landing page, whose switch shows the two ways
  await scene('screen');
  hold = true; await sleep(150);
  await page.goto(`${URL}/__docs/landing/index.html?lang=${LANG}`);
  await page.addStyleTag({ content: `
    body>*:not(main):not(#__cur){display:none!important}
    main>*:not(#screen){display:none!important} html,body{overflow:hidden}
    #screen{height:100vh;box-sizing:border-box;padding-top:28px;display:flex;flex-direction:column;gap:24px}
    #screen .intro,#screen .scr{padding-top:0;padding-bottom:0;margin:0}
    #screen .scr{row-gap:18px}#screen .scr .grad{min-height:470px;padding-block:28px}` });
  // Its icons are a web font: without the network they would be words, so then they are left out.
  await page.evaluate(async () => {
    const got = await document.fonts.load('24px "Material Symbols Sharp"', 'home').catch(() => []);
    if (!got.length) for (const i of document.querySelectorAll('#screen .i')) i.style.visibility = 'hidden';
    await document.fonts.ready;
  });
  hold = false;
  await page.mouse.move(mx, my);
  await until(0.12);
  const modes = page.locator('#mode button');
  await point(modes.nth(0));
  await point('#screen .mark', { dy: 50 });
  await until(0.32);
  await click(modes.nth(1));                                 // Show me how
  await point('#screen .panel .how', { at: [0.6, 1.5] });
  await until(0.5);
  for (const [i, at] of [[0, 0.66], [1, 0.76], [2, 1]]) { await point(page.locator('#screen .tell li').nth(i), { at: [0.6, 0.3] }); if (i === 2) acted(); await until(at); }

  // 16. Closing card
  await scene('outro');
  hold = true; await sleep(150);
  await page.goto(`${URL}/__card/outro`);
  hold = false; acted();
  await sleep(1500);

  await scene(null);
  recording = false; await capture;
  const end = now();
  await browser.close();

  // frames.txt for ffmpeg, with each frame shown until the next one
  let list = '';
  frames.forEach((f, i) => { list += `file '${f.name}'\nduration ${((frames[i + 1]?.t ?? end) - f.t).toFixed(3)}\n`; });
  list += `file '${frames[frames.length - 1].name}'\n`;
  fs.writeFileSync(path.join(OUT, 'frames.txt'), list);
  fs.writeFileSync(path.join(OUT, 'timeline.json'), JSON.stringify({ duration: end, scenes: timeline }, null, 2));
  console.log(`${frames.length} frames, ${end.toFixed(1)}s, ${(frames.length / end).toFixed(1)} fps`);
})().catch(e => { console.error(e); process.exit(1); });
