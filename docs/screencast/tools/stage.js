// Staged screenshots of the running demo stack for the landing page: Today, the tool switches,
// the models, and an ask being given a When, each in a Mac or Windows window, saved as WebP.
//
//   node stage.js [lang]
//
// Run it right after take.sh, while the take's stack is still up (start.sh): the conversation,
// the agents and the memory it made are what the pictures show. lang is en (default), de, fr or
// es; the pictures go to docs/landing/shots/<name>.webp (<name>.<lang>.webp for the others).
const { chromium } = require('playwright');
const { execFileSync } = require('child_process');
const fs = require('fs');
const path = require('path');

const URL = process.env.CHAT_URL || 'http://127.0.0.1:3000';
const LANG = process.argv[2] || 'en';
const C = JSON.parse(execFileSync('python3', [path.join(__dirname, 'content.py'), LANG], { encoding: 'utf8' }));
const SHOTS = path.join(__dirname, '..', '..', 'landing', 'shots');
const W = 1280, H = 860;
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

// A window around a picture of the page: macOS's title bar with its three lights, or Windows'
// with its three buttons on the right. Drawn here, at twice the size, so it is as sharp as the page.
function frame(png, os) {
  const src = 'data:image/png;base64,' + png.toString('base64');
  const bar = os === 'mac'
    ? `<div class="bar mac"><i style="background:#ff5f57"></i><i style="background:#febc2e"></i><i style="background:#28c840"></i><span>Cedar</span></div>`
    : `<div class="bar win"><span>Cedar</span><b>&#x2013;</b><b>&#x25A1;</b><b>&#x2715;</b></div>`;
  return `<!doctype html><meta charset="utf-8"><style>
    html,body{margin:0;background:transparent}
    body{padding:48px 56px 72px;width:${W}px;font-family:-apple-system,'Segoe UI',sans-serif}
    .win-frame{border-radius:${os === 'mac' ? 12 : 8}px;overflow:hidden;background:#fff;
      box-shadow:0 0 0 1px rgba(13,16,32,.12),0 24px 60px rgba(13,16,32,.22),0 6px 16px rgba(13,16,32,.08)}
    .bar{height:${os === 'mac' ? 38 : 34}px;display:flex;align-items:center;background:#eceef6;border-bottom:1px solid #dde0ee;font-size:13px;color:#3a4058}
    .mac{gap:8px;padding:0 14px}.mac i{width:12px;height:12px;border-radius:50%}.mac span{margin-left:12px;font-weight:600}
    .win{padding-left:14px;background:#f3f4f9}.win span{flex:1;font-weight:500}
    .win b{width:46px;height:100%;display:flex;align-items:center;justify-content:center;font-weight:400;font-size:14px}
    img{display:block;width:${W}px;height:${H}px}
  </style><div class="win-frame">${bar}<img src="${src}"></div>`;
}

(async () => {
  const browser = await chromium.launch();
  const ctx = await browser.newContext({ viewport: { width: W, height: H }, deviceScaleFactor: 2, locale: C.locale, timezoneId: 'Europe/Berlin' });
  const page = await ctx.newPage();
  page.setDefaultTimeout(15000);
  const pictures = {};
  const snap = async (name) => { await sleep(700); pictures[name] = await page.screenshot(); };

  // Today, opened on Now, with the day so far under Earlier and the agents under Ahead
  await page.goto(URL + '/today/');
  await page.locator('#earlier li.row').first().waitFor();
  await sleep(800);
  await page.evaluate(() => { document.activeElement?.blur(); for (const e of [document.scrollingElement, ...document.querySelectorAll('*')]) if (e.scrollTop > 0) e.scrollTop = 0; });
  await snap('today');

  // An ask being given a When: every weekday at 7
  await page.locator('#ask-input').fill(C.today_ask);
  await page.locator('#when label:has(input[value="every"])').click();
  await page.locator('#every-frequency').selectOption('weekdays');
  await page.evaluate(() => document.activeElement?.blur());
  await page.locator('#ask').evaluate((e) => e.scrollIntoView({ block: 'center' }));
  await snap('schedule');
  await page.locator('#ask-input').fill('');

  // Settings in the conversations: the tool switches and the models
  await page.goto(URL + '/chat/');
  await page.locator('#home-recents > *').first().click();   // the spending conversation
  await page.locator('#more-btn').waitFor();
  await sleep(800);
  await page.locator('#more-btn').click();
  await page.locator('#settings-btn').click();
  const nav = (id) => page.locator(`.settings-nav-item[data-page="${id}"]`);
  await nav('tools').click();
  await snap('tools');
  await nav('model').click();
  await snap('server');
  await browser.close();

  // Into windows, then WebP
  const b2 = await chromium.launch();
  const fp = await (await b2.newContext({ deviceScaleFactor: 2 })).newPage();
  const suffix = LANG === 'en' ? '' : '.' + LANG;
  const out = [
    ['today', 'mac', 'today-mac'], ['today', 'win', 'today-windows'],
    ['schedule', 'mac', 'schedule'], ['tools', 'mac', 'tools'], ['server', 'mac', 'server'],
  ];
  for (const [shot, os, name] of out) {
    await fp.setContent(frame(pictures[shot], os));
    await fp.locator('img').evaluate((i) => i.decode());
    const png = await fp.locator('body').screenshot({ omitBackground: true });
    const tmp = path.join(SHOTS, `.${name}.png`);
    fs.writeFileSync(tmp, png);
    const dest = path.join(SHOTS, `${name}${suffix}.webp`);
    execFileSync('python3', ['-c', 'import sys; from PIL import Image; im = Image.open(sys.argv[1]); im = im.resize((im.width // 2 * 3 // 2, im.height // 2 * 3 // 2), Image.LANCZOS); im.save(sys.argv[2], "WEBP", quality=86, method=6)', tmp, dest]);
    fs.rmSync(tmp);
    console.log(dest, (fs.statSync(dest).size / 1024).toFixed(0) + ' KB');
  }
  await b2.close();
})().catch((e) => { console.error(e); process.exit(1); });
