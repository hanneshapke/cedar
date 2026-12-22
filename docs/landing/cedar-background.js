/*
 * Cedar living background: the hero and footer animation, in orange.
 * Plain JavaScript, no dependency, no build step, no network request.
 *
 * WHAT IT DOES
 *   A grid of characters behaves like water. When the section first comes into view, a drop lands
 *   and a ripple crosses it. After that, a small group of characters lights up around the pointer,
 *   follows it and fades behind it. A click makes a new drop. With no pointer, a soft drop falls
 *   every few seconds. The footer also gets its dark, irregular orange gradient with grain.
 *
 * HOW TO USE IT
 *   1. Load the file:      <script src="cedar-background.js" defer></script>
 *   2. Mark the sections:  <section data-cedar-background="hero"> ... </section>
 *                          <footer  data-cedar-background="footer"> ... </footer>
 *   3. Mark the text that must stay readable, so the characters calm down behind it:
 *                          <h1 data-quiet> ... </h1>
 *
 *   The section needs a height of its own (the design uses about 86svh for the hero, 100svh for
 *   the footer). Its content needs no change: everything is drawn behind it. Use dark text on a
 *   white hero, and white text in the footer.
 *
 *   Font: the characters are set in DM Mono, weight 500. Load it on the page (Google Fonts or
 *   self-hosted). Without it the system monospace font is used.
 *
 *   For a section added after the page has loaded:
 *     const bg = CedarBackground.create(element, 'hero');   // or 'footer'
 *     bg.refresh();   // after its text or layout changed
 *     bg.destroy();   // before removing it
 *
 * PLEASE KEEP
 *   Only the hero and the footer use it. It stops when off screen. For visitors who ask for
 *   reduced motion there are no ripples and no drops, only the light around the pointer.
 */
(() => {
  'use strict';

  const PRESETS = {
    hero: {
      ink: '#141a18',        // characters
      hot: '#ff7a1a',        // the strongest characters
      rest: 0.10,            // opacity at rest
      start: [0.5, 0.42],    // where the first drop lands, as a share of width and height
      gradient: null
    },
    footer: {
      ink: '#f7f6f3',
      hot: '#ffb67f',
      rest: 0.12,
      start: [0.5, 0.35],
      gradient: ['#0f1413', '#0f1413', '#0f1413', '#1c1510', '#54230a', '#d9560a', '#ff7a1a']
    }
  };

  const GLYPHS = [...'·:+=*#%@'];   // from calm to strong
  const CELL = 16;                  // px between two characters
  const HALO = 130;                 // px, radius of the light around the pointer
  const TRAIL = 0.7;                // seconds, how long it lingers
  const SPEED = 480;                // px per second, speed of a ripple
  const ORGANIC = 0.55;             // 0 = perfect circles
  const IDLE = 7;                   // seconds without a pointer before a drop falls

  const calm = matchMedia('(prefers-reduced-motion: reduce)');
  const bell = v => Math.exp(-v * v);
  const noise = (x, y, t) =>
    (Math.sin(x * 0.011 + t * 0.9) + Math.sin(y * 0.014 - t * 0.7) +
     Math.sin((x + y) * 0.008 + t * 0.5) + Math.sin((x - y) * 0.019 - t * 1.1)) / 4;

  function layer(host, name) {
    const canvas = document.createElement('canvas');
    canvas.dataset.cedarLayer = name;
    canvas.setAttribute('aria-hidden', 'true');
    Object.assign(canvas.style, {
      position: 'absolute', inset: '0', width: '100%', height: '100%', zIndex: '-1', pointerEvents: 'none'
    });
    host.prepend(canvas);
    return canvas;
  }

  /* The gradient: noise bent by itself, drawn small once and stretched by the browser. */
  function paintGradient(canvas, width, height, stops) {
    const SEED = 57, W = 300, H = Math.max(60, Math.min(500, Math.round(300 * height / width)));
    const smooth = t => t * t * t * (t * (t * 6 - 15) + 10);
    const hash = (x, y) => { const s = Math.sin(x * 127.1 + y * 311.7 + SEED * 17.3) * 43758.5453; return s - Math.floor(s); };
    const value = (x, y) => {
      const i = Math.floor(x), j = Math.floor(y), u = smooth(x - i), v = smooth(y - j);
      return (hash(i, j) * (1 - u) + hash(i + 1, j) * u) * (1 - v) +
             (hash(i, j + 1) * (1 - u) + hash(i + 1, j + 1) * u) * v;
    };
    const field = new Float32Array(W * H);
    let low = Infinity, high = -Infinity;
    for (let y = 0, k = 0; y < H; y++) for (let x = 0; x < W; x++, k++) {
      const p = x / W * 1.5, q = y / W * 2.3, a = value(p + 3, q + 7), b = value(p + 11, q + 2);
      const v = value(p * 0.9 + a * 1.9, q * 1.1 + b * 1.5) * 0.8 + value(p * 2 + b * 2, q * 1.7 + a * 2) * 0.2 +
        (0.42 - y / H) * 1.7 + (x / W - 0.5) * 0.7;   // bright at the top right, dark behind the text
      field[k] = v; low = Math.min(low, v); high = Math.max(high, v);
    }
    const rgb = stops.map(h => [1, 3, 5].map(i => parseInt(h.slice(i, i + 2), 16)));
    canvas.width = W; canvas.height = H;
    const ctx = canvas.getContext('2d'), image = ctx.createImageData(W, H);
    field.forEach((v, k) => {
      const t = Math.max(0, v - low) / (high - low) * (rgb.length - 1), i = Math.min(rgb.length - 2, Math.floor(t));
      const u = smooth(t - i) * 0.4 + (t - i) * 0.6;
      for (let c = 0; c < 3; c++) image.data[k * 4 + c] = rgb[i][c] + (rgb[i + 1][c] - rgb[i][c]) * u;
      image.data[k * 4 + 3] = 255;
    });
    ctx.putImageData(image, 0, 0);
  }

  function paintGrain(canvas, width, height) {
    const tile = document.createElement('canvas'); tile.width = tile.height = 220;
    const t = tile.getContext('2d'), image = t.createImageData(220, 220);
    for (let i = 0; i < image.data.length; i += 4) {
      image.data[i] = image.data[i + 1] = image.data[i + 2] = 128 + (Math.random() + Math.random() - 1) * 110;
      image.data[i + 3] = 255;
    }
    t.putImageData(image, 0, 0);
    canvas.width = width; canvas.height = height;
    const ctx = canvas.getContext('2d');
    ctx.fillStyle = ctx.createPattern(tile, 'repeat'); ctx.fillRect(0, 0, width, height);
  }

  const active = new WeakMap();

  function create(host, preset = 'hero') {
    if (active.has(host)) return active.get(host);
    const look = typeof preset === 'string' ? PRESETS[preset] : { ...PRESETS.hero, ...preset };
    if (!look) throw new Error(`CedarBackground: unknown preset "${preset}"`);

    if (getComputedStyle(host).position === 'static') host.style.position = 'relative';
    host.style.isolation = 'isolate';
    host.style.overflow = 'hidden';

    // Each layer is put first, so the last one created is the furthest back.
    const canvas = layer(host, 'characters'), ctx = canvas.getContext('2d');
    let grain, back;
    if (look.gradient) {
      grain = layer(host, 'grain'); grain.style.opacity = '0.28'; grain.style.mixBlendMode = 'overlay';
      back = layer(host, 'gradient');
      host.style.backgroundColor = look.gradient[0];
    }

    const n = GLYPHS.length;
    const mouse = { x: 0, y: 0, tx: 0, ty: 0, on: false, gain: 0 };
    let W, H, dpr, cols, rows, energy, seed, quiet, atlas, tile;
    let drops = [], last = 0, clock = 0, idle = 0, live = false, begun = false, gone = false;

    function build() {
      if (gone) return;
      W = host.clientWidth; H = host.clientHeight;
      if (!W || !H) return;
      dpr = Math.min(devicePixelRatio || 1, 2);
      canvas.width = W * dpr; canvas.height = H * dpr;
      cols = Math.ceil(W / CELL) + 1; rows = Math.ceil(H / CELL) + 1;
      energy = new Float32Array(cols * rows);
      seed = Float32Array.from(energy, () => Math.random());

      // Characters calm down behind anything marked data-quiet.
      const o = canvas.getBoundingClientRect();
      const boxes = [...host.querySelectorAll('[data-quiet]')].map(e => {
        const r = e.getBoundingClientRect();
        return [r.left - o.left, r.top - o.top, r.right - o.left, r.bottom - o.top];
      });
      quiet = energy.map((_, k) => {
        const x = k % cols * CELL, y = Math.floor(k / cols) * CELL;
        return boxes.reduce((m, b) => Math.min(m, 0.3 + 0.7 * Math.min(1,
          Math.hypot(Math.max(b[0] - x, 0, x - b[2]), Math.max(b[1] - y, 0, y - b[3])) / 90)), 1);
      });

      // Every character is drawn once here, then stamped: far faster than fillText on each frame.
      tile = Math.ceil(CELL * 1.5 * dpr);
      atlas = document.createElement('canvas'); atlas.width = tile * n; atlas.height = tile * 2;
      const a = atlas.getContext('2d');
      a.font = `500 ${CELL * 0.88 * dpr}px "DM Mono", ui-monospace, monospace`;
      a.textAlign = 'center'; a.textBaseline = 'middle';
      [look.ink, look.hot].forEach((color, row) => {
        a.fillStyle = color;
        GLYPHS.forEach((g, i) => a.fillText(g, tile * (i + 0.5), tile * (row + 0.5)));
      });

      if (back) { paintGradient(back, W, H, look.gradient); paintGrain(grain, W, H); }
    }

    const drop = (x, y, power, intro = false) => drops.push({ x, y, power, intro, age: 0, r: 0 });

    function frame(now) {
      if (!live || gone) return;
      requestAnimationFrame(frame);
      if (!energy) return;
      const dt = Math.max(0, Math.min((now - last) / 1000 || 0, 0.05)), reach = Math.hypot(W, H);
      last = now; clock += dt; idle += dt;

      if (idle > IDLE && !calm.matches) {
        idle = 0;
        drop(W * (0.25 + Math.random() * 0.6), H * (0.15 + Math.random() * 0.4), 0.6);
      }
      drops.forEach(d => { d.age += dt; d.r = SPEED * Math.pow(d.age, 0.88); });
      drops = drops.filter(d => d.r < reach + 400);

      // The pointer waits until the first ripple has passed over it.
      const intro = drops.find(d => d.intro);
      const ready = mouse.on && (!intro || intro.r > Math.hypot(mouse.tx - intro.x, mouse.ty - intro.y) + 160);
      mouse.gain += ((ready ? 1 : 0) - mouse.gain) * (1 - Math.exp(-dt * 5));
      const follow = 1 - Math.exp(-dt * 11);
      mouse.x += (mouse.tx - mouse.x) * follow; mouse.y += (mouse.ty - mouse.y) * follow;

      const fade = Math.exp(-dt / TRAIL * 2.2), attack = 1 - Math.exp(-dt * 16), width = 46, gap = 105;
      ctx.clearRect(0, 0, canvas.width, canvas.height);

      for (let j = 0, k = 0; j < rows; j++) for (let i = 0; i < cols; i++, k++) {
        const x = i * CELL, y = j * CELL, s = seed[k], bend = noise(x, y, clock) * ORGANIC;
        let px = 0, py = 0, wave = 0;

        // Ripples: one clear front, then two softer ones. They push the characters a little.
        for (const d of drops) {
          const dx = x - d.x, dy = y - d.y, dist = Math.hypot(dx, dy) || 1, q = dist + bend * 75 - d.r;
          if (q > width * 2.5 || q < -gap * 2 - width * 2.5) continue;
          const v = (bell(q / width) + 0.5 * bell((q + gap) / width) + 0.22 * bell((q + gap * 2) / width)) *
            Math.exp(-d.r / reach * 1.3) * d.power;
          wave += v; px += dx / dist * v * CELL * 0.7; py += dy / dist * v * CELL * 0.7;
        }

        // Light around the pointer: quick to rise, slow to fade, which leaves the trail.
        let e = energy[k] * fade;
        if (mouse.gain > 0.01) {
          const m = Math.hypot(x - mouse.x, y - mouse.y) / (HALO * (1 + bend * 1.5));
          if (m < 1) { const aim = Math.pow(1 - m, 0.8) * mouse.gain; if (aim > e) e += (aim - e) * attack; }
        }
        energy[k] = e;

        const v = Math.min(1, Math.max(wave, e) * (0.65 + s * 0.55));
        const alpha = (look.rest * (0.5 + s * 0.5 + bend * 0.6) + v * 0.95) * quiet[k];
        if (alpha < 0.012) continue;
        const g = Math.min(n - 1, Math.floor(v * n)), size = tile * (0.8 + v * 0.35);
        ctx.globalAlpha = Math.min(1, alpha);
        ctx.drawImage(atlas, g * tile, v > 0.72 ? tile : 0, tile, tile,
          (x + px) * dpr - size / 2, (y + py) * dpr - size / 2, size, size);
      }
    }

    const at = e => { const r = canvas.getBoundingClientRect(); return [e.clientX - r.left, e.clientY - r.top]; };
    const move = e => {
      const [x, y] = at(e);
      if (!mouse.on) { mouse.x = x; mouse.y = y; }
      mouse.tx = x; mouse.ty = y; mouse.on = true; idle = 0;
    };
    const leave = () => { mouse.on = false; };
    const off = new AbortController(), on = (type, fn) => host.addEventListener(type, fn, { signal: off.signal });
    on('pointermove', move);
    on('pointerdown', e => {
      move(e);
      if (!calm.matches && !e.target.closest('a, button, input, select, textarea')) drop(...at(e), 0.75);
    });
    on('pointerup', e => { if (e.pointerType !== 'mouse') leave(); });
    on('pointercancel', leave);
    on('pointerleave', leave);

    build();
    document.fonts?.load('500 16px "DM Mono"').then(build, () => {});
    document.fonts?.ready.then(build);   // text may have moved once its own font arrived
    const sized = new ResizeObserver(() => { if (host.clientWidth !== W || host.clientHeight !== H) build(); });
    sized.observe(host);
    const seen = new IntersectionObserver(([entry]) => {
      const was = live; live = entry.isIntersecting;
      if (live && !begun && !calm.matches && W) { begun = true; drop(W * look.start[0], H * look.start[1], 1.25, true); }
      if (live && !was) { last = performance.now(); requestAnimationFrame(frame); }
    }, { threshold: 0.05 });
    seen.observe(host);

    const api = {
      refresh: build,
      destroy() {
        gone = true; off.abort(); sized.disconnect(); seen.disconnect();
        [canvas, grain, back].forEach(c => c?.remove()); active.delete(host);
      }
    };
    active.set(host, api);
    return api;
  }

  const start = () => document.querySelectorAll('[data-cedar-background]')
    .forEach(host => create(host, host.dataset.cedarBackground || 'hero'));
  window.CedarBackground = { create, start };
  if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', start); else start();
})();
