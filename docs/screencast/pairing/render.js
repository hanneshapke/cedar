#!/usr/bin/env node
// Film film.html: set its clock to each frame's time, take a picture, and hand the pictures to
// ffmpeg. The film is drawn, so every take is the same.
//
//   render.js <lang> <timeline.json> <out.mp4>        the whole film, 30 frames a second, no sound
//   render.js <lang> <timeline.json> <out.png> <s>    one frame, at <s> seconds
//
// lang is en, de, fr or es: what is written in the film (strings.js).
//
// Playwright comes from ../tools (npm install there) or from the system.
const path = require('path');
const fs = require('fs');
const { spawn } = require('child_process');
let chromium;
try { ({ chromium } = require('playwright')); } catch { ({ chromium } = require(path.join(__dirname, '../tools/node_modules/playwright'))); }

const FPS = 30;
const [lang, timelineFile, out, at] = process.argv.slice(2);
if (!timelineFile || !out) { console.error('usage: render.js <lang> <timeline.json> <out.mp4 | out.png seconds>'); process.exit(1); }

(async () => {
    const timeline = JSON.parse(fs.readFileSync(timelineFile, 'utf8'));
    const browser = await chromium.launch();
    const page = await browser.newPage({ viewport: { width: 1920, height: 1080 } });
    await page.addInitScript(([t, l]) => { window.TIMELINE = t; window.LANG = l; }, [timeline, lang]);
    await page.goto('file://' + path.join(__dirname, 'film.html'));
    await page.evaluate(() => window.ready);
    if (at !== undefined) {
        await page.evaluate(s => window.setTime(s), +at);
        await page.screenshot({ path: out });
        return browser.close();
    }
    const frames = Math.round(await page.evaluate(() => window.DURATION) * FPS);
    const ffmpeg = spawn('ffmpeg', ['-loglevel', 'error', '-y', '-f', 'image2pipe', '-framerate', String(FPS), '-c:v', 'png', '-i', '-',
        '-c:v', 'libx264', '-preset', 'slow', '-crf', '16', '-pix_fmt', 'yuv420p', '-movflags', '+faststart', out], { stdio: ['pipe', 'inherit', 'inherit'] });
    const done = new Promise((ok, fail) => ffmpeg.on('close', code => code ? fail(new Error('ffmpeg failed')) : ok()));
    for (let i = 0; i < frames; i++) {
        await page.evaluate(s => window.setTime(s), i / FPS);
        const png = await page.screenshot({ type: 'png' });
        if (!ffmpeg.stdin.write(png)) await new Promise(r => ffmpeg.stdin.once('drain', r));
        if (i % 150 === 0) console.error(`frame ${i} of ${frames}`);
    }
    ffmpeg.stdin.end(); await done; await browser.close();
    console.error(`wrote ${out}`);
})().catch(e => { console.error(e); process.exit(1); });
