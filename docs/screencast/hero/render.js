#!/usr/bin/env node
// Photograph hero.html 30 times a second and hand the pictures to ffmpeg.
//
//   render.js [lang] [out.mp4]          the whole film, no sound (default: en, hero.<lang>.silent.mp4 here)
//   HERO=hero-v2.html render.js ...     the second look
//   render.js --sheet 2,6,9.5 out.png   only these seconds, side by side: a quick look while working on it
const { chromium } = require('playwright');
const { spawn, execFileSync } = require('child_process');
const path = require('path'), fs = require('fs'), os = require('os');
const FPS = 30;
(async () => {
  const args = process.argv.slice(2), sheet = args[0] === '--sheet';
  const lang = sheet ? 'en' : args[0] || 'en';
  const browser = await chromium.launch();
  const page = await browser.newPage({ viewport: { width: 1000, height: 800 }, deviceScaleFactor: 1 });
  page.on('pageerror', e => { console.error('page error:', e.message); process.exitCode = 1; });
  await page.goto('file://' + path.join(__dirname, process.env.HERO || 'hero.html') + '?lang=' + lang + '#still', { waitUntil: 'networkidle' });
  await page.evaluate(() => document.fonts.ready);
  const film = page.locator('#film');
  if (sheet) {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'hero-')), times = args[1].split(',').map(Number), files = [];
    for (const [i, t] of times.entries()) { await page.evaluate(t => window.render(t), t); files.push(path.join(dir, i + '.png')); await film.screenshot({ path: files[i] }); }
    const cols = Math.min(times.length, 3), rows = Math.ceil(times.length / cols);
    execFileSync('ffmpeg', ['-v', 'error', '-y', ...files.flatMap(f => ['-i', f]), '-filter_complex', `${files.map((_, i) => `[${i}]scale=667:-1[v${i}]`).join(';')};${files.map((_, i) => `[v${i}]`).join('')}xstack=inputs=${files.length}:layout=${files.map((_, i) => `${(i % cols) * 667}_${Math.floor(i / cols) * 534}`).join('|')}:fill=white`, args[2]].filter(Boolean));
    if (times.length === 1) fs.copyFileSync(files[0], args[2]);
    await browser.close(); return;
  }
  const out = args[1] || path.join(__dirname, `hero.${lang}.silent.mp4`);
  const ff = spawn('ffmpeg', ['-v', 'error', '-y', '-f', 'image2pipe', '-framerate', String(FPS), '-c:v', 'png', '-i', '-', '-c:v', 'libx264', '-preset', 'slow', '-crf', '14', '-pix_fmt', 'yuv420p', out], { stdio: ['pipe', 'inherit', 'inherit'] });
  const seconds = await page.evaluate(() => window.DURATION);
  for (let i = 0; i < seconds * FPS; i++) {
    await page.evaluate(t => window.render(t), i / FPS);
    if (!ff.stdin.write(await film.screenshot())) await new Promise(r => ff.stdin.once('drain', r));
  }
  ff.stdin.end(); await new Promise(r => ff.on('close', r)); await browser.close();
  console.log(out);
})();
