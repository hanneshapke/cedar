'use strict';

// Memory as a network, for Settings → Memory → Graph (see memory.js), shared by every UI. It
// draws cedar's `GET /v1/memory/graph`, `{nodes, edges, total, left_out}`: every memory a mark,
// and a line wherever two are linked by what cedar already stores (saved in the same
// conversation, sharing a topic, shown together to a run, one replacing the other).
//
//   - Colour and shape say which of the three lists a memory is in: about you (a circle), a
//     conversation (a square), a way of working (a diamond). Size is its rank, how much it
//     weighs when Cedar decides what to recall. A pinned memory wears a ring; an archived one is
//     hollow.
//   - The legend's entries hide and show their marks and lines.
//   - Pointing at a mark, or moving to it with Tab, lights up what it is linked to, names it and
//     shows its text; choosing it tells the page, which shows the memory with its actions.
//   - The picture is alive: it unfolds when first drawn, a mark dragged pulls what it is linked
//     to along and settles back when let go, and what is left closes up when the legend hides
//     something. With reduced motion asked for, it is drawn at rest and only moves by hand.
//   - The background is dragged to move the picture, and zoomed with the buttons (or a pinch);
//     until then the view follows the memories as they settle.
//
//   cedarMemoryGraph.element(graph, { selected, onSelect }) -> HTMLElement
//   cedarMemoryGraph.links(graph, id) -> [{ node, reasons: [string] }]   what a memory is linked to, and why
//
// The layout is worked out here, step by step, from the same start for the same graph; a redraw
// picks up where the last one left each memory. It needs nothing from the app but `tr`. Memory text is only ever set as text.

const cedarMemoryGraph = (() => {
  const SVG = 'http://www.w3.org/2000/svg';
  const GROUPS = ['about', 'episodes', 'procedures'];
  const EDGE_KINDS = ['conversation', 'topic', 'recalled', 'superseded', 'merged'];
  const DIRECTED = ['superseded', 'merged'];
  // What the legend has switched off; kept while the page stays open, across redraws.
  const hidden = new Set();
  // Whether the picture fills the window; kept across redraws, which choosing a memory causes.
  let expanded = false;
  // Escape leaves the full-window picture, wherever it is.
  document.addEventListener('keydown', (ev) => {
    if (ev.key !== 'Escape' || !expanded) return;
    document.querySelector('.cedar-mgraph.expanded .cedar-mgraph-expand')?.click();
  });

  // The zoom buttons' icons, drawn rather than taken from a font, which may lack them.
  const ICONS = {
    fit: 'M3 7V3h4M13 3h4v4M17 13v4h-4M7 17H3v-4M7 10h6M10 7v6',
    expand: 'M12 3h5v5M17 3l-6 6M8 17H3v-5M3 17l6-6',
    collapse: 'M16 9h-5V4M11 9l6-6M4 11h5v5M9 11l-6 6',
  };
  function icon(name) {
    const s = svg('svg', { viewBox: '0 0 20 20', width: 14, height: 14, 'aria-hidden': 'true' });
    s.append(svg('path', { d: ICONS[name], fill: 'none', stroke: 'currentColor', 'stroke-width': 1.6, 'stroke-linecap': 'round', 'stroke-linejoin': 'round' }));
    return s;
  }

  const groupOf = (node) => (node.kind === 'episode' ? 'episodes' : node.kind === 'procedure' ? 'procedures' : 'about');
  const isActive = (node) => !node.archived_at && !node.superseded_by;
  const radius = (node) => 4.5 + 5 * Math.min(Math.max(node.rank || 0, 0), 1.5);

  function el(tag, className, text) {
    const e = document.createElement(tag);
    if (className) e.className = className;
    if (text !== undefined) e.textContent = text;
    return e;
  }

  function svg(tag, attrs = {}) {
    const e = document.createElementNS(SVG, tag);
    for (const [k, v] of Object.entries(attrs)) e.setAttribute(k, String(v));
    return e;
  }

  const short = (text, max) => (text.length > max ? `${text.slice(0, max - 1).trimEnd()}…` : text);

  // Where each memory was last drawn, by id, kept while the page stays open: a redraw (choosing
  // a memory, pinning one, showing the archive) starts from the picture as it was, and a memory
  // new to it starts beside what it is linked to, so nothing jumps.
  const placed = new Map();
  const calm = () => typeof matchMedia === 'function' && matchMedia('(prefers-reduced-motion: reduce)').matches;

  /**
   * The forces that place the memories, worked one step at a time so the picture can be watched
   * settling and pulled about: every mark pushes the others away, a line pulls the two it joins
   * together, a weak pull to the middle keeps the unlinked from drifting off, and no two marks
   * overlap. `heat` (alpha) cools as it settles; at rest nothing moves until something warms it.
   * Positions are `{x, y, vx, vy, fx, fy}`; `fx`/`fy` hold a mark that is being dragged.
   */
  function forces(nodes, edges, pos) {
    const n = nodes.length;
    const index = new Map(nodes.map((node, i) => [node.id, i]));
    const degree = new Uint16Array(n);
    const links = [];
    for (const e of edges) {
      const a = index.get(e.source);
      const b = index.get(e.target);
      if (a === undefined || b === undefined || a === b) continue;
      degree[a] += 1;
      degree[b] += 1;
      links.push({ a, b, kind: e.kind });
    }
    for (const l of links) {
      // A hub's lines each pull less, so it does not crush what hangs off it.
      l.strength = (l.kind === 'topic' ? 0.5 : 1) / Math.min(degree[l.a], degree[l.b]);
      l.bias = degree[l.a] / (degree[l.a] + degree[l.b]);
      l.length = l.kind === 'topic' ? 46 : 34;
    }
    const size = nodes.map((node) => radius(node) + 3);
    const charge = -75;
    const gravity = 0.05;
    const sim = {
      alpha: 0,
      target: 0,
      active: new Uint8Array(n).fill(1),
      settled: () => sim.alpha < 0.004 && sim.target === 0,
      heat(a) { sim.alpha = Math.max(sim.alpha, a); },
      tick() {
        const { alpha, active } = sim;
        for (let i = 0; i < n; i += 1) {
          if (!active[i]) continue;
          const p = pos[i];
          for (let j = i + 1; j < n; j += 1) {
            if (!active[j]) continue;
            const q = pos[j];
            let x = q.x - p.x;
            let y = q.y - p.y;
            let d2 = x * x + y * y;
            if (d2 < 1e-4) { x = 0.01 * ((i % 7) - 3) + 0.003; y = 0.01 * ((j % 5) - 2) + 0.002; d2 = x * x + y * y; }
            // Push apart, weaker with distance, and not at all from far off, which would send the
            // unlinked to the rim.
            if (d2 > 90000) continue;
            const f = (charge * alpha) / Math.max(d2, 25);
            p.vx += x * f; p.vy += y * f;
            q.vx -= x * f; q.vy -= y * f;
            // And never on top of each other.
            const r = size[i] + size[j];
            if (d2 < r * r) {
              const d = Math.sqrt(d2);
              const push = ((r - d) / d) * 0.35;
              p.vx -= x * push; p.vy -= y * push;
              q.vx += x * push; q.vy += y * push;
            }
          }
        }
        for (const l of links) {
          if (!active[l.a] || !active[l.b]) continue;
          const s = pos[l.a];
          const t = pos[l.b];
          const x = t.x + t.vx - s.x - s.vx || 0.01;
          const y = t.y + t.vy - s.y - s.vy || 0.01;
          const d = Math.sqrt(x * x + y * y);
          const f = ((d - l.length) / d) * alpha * l.strength;
          t.vx -= x * f * l.bias; t.vy -= y * f * l.bias;
          s.vx += x * f * (1 - l.bias); s.vy += y * f * (1 - l.bias);
        }
        for (let i = 0; i < n; i += 1) {
          const p = pos[i];
          if (p.fx !== null && p.fx !== undefined) {
            p.x = p.fx; p.y = p.fy; p.vx = 0; p.vy = 0;
            continue;
          }
          if (!active[i]) { p.vx = 0; p.vy = 0; continue; }
          p.vx -= p.x * gravity * alpha;
          p.vy -= p.y * gravity * alpha;
          p.vx *= 0.6;
          p.vy *= 0.6;
          p.x += p.vx;
          p.y += p.vy;
        }
        sim.alpha += (sim.target - sim.alpha) * 0.025;
      },
      /** Run until it is at rest, without drawing in between. */
      settle(most = 400) {
        for (let k = 0; k < most && !sim.settled(); k += 1) sim.tick();
        if (sim.target === 0 && sim.settled()) sim.alpha = 0;
      },
    };
    return sim;
  }

  /** Where each memory starts: where it was, else beside what it is linked to, else a spiral. */
  function start(nodes, edges) {
    const near = new Map();
    for (const e of edges) {
      if (!near.has(e.source)) near.set(e.source, []);
      if (!near.has(e.target)) near.set(e.target, []);
      near.get(e.source).push(e.target);
      near.get(e.target).push(e.source);
    }
    let known = 0;
    const pos = nodes.map((node, i) => {
      const was = placed.get(node.id);
      if (was) {
        known += 1;
        return { x: was.x, y: was.y, vx: 0, vy: 0, fx: null, fy: null };
      }
      const a = i * 2.399963;
      const by = (near.get(node.id) || []).map((id) => placed.get(id)).filter(Boolean);
      if (by.length) {
        const x = by.reduce((s, p) => s + p.x, 0) / by.length;
        const y = by.reduce((s, p) => s + p.y, 0) / by.length;
        return { x: x + 12 * Math.cos(a), y: y + 12 * Math.sin(a), vx: 0, vy: 0, fx: null, fy: null };
      }
      // A tight sunflower spiral that the forces open out: spread, and the same for the same graph.
      const r = 9 * Math.sqrt(i + 0.5);
      return { x: r * Math.cos(a), y: r * Math.sin(a), vx: 0, vy: 0, fx: null, fy: null };
    });
    return { pos, known };
  }

  /** Where each node goes, at rest: the same forces, run to the end. */
  function layout(nodes, edges) {
    const pos = nodes.map((_, i) => {
      const r = 9 * Math.sqrt(i + 0.5);
      const a = i * 2.399963;
      return { x: r * Math.cos(a), y: r * Math.sin(a), vx: 0, vy: 0, fx: null, fy: null };
    });
    if (nodes.length < 2) return pos.map(({ x, y }) => ({ x, y }));
    const sim = forces(nodes, edges, pos);
    sim.heat(1);
    sim.settle();
    return pos.map(({ x, y }) => ({ x, y }));
  }

  /** Why two memories are linked, in words, as seen from `id`. */
  function reason(edge, id) {
    switch (edge.kind) {
      case 'topic': return tr('memory.graph.why.topic', { topics: (edge.topics || []).join(', ') });
      case 'recalled': return tr('memory.graph.why.recalled', { count: edge.weight });
      case 'superseded': return tr(edge.source === id ? 'memory.graph.why.replacedBy' : 'memory.graph.why.replaces');
      case 'merged': return tr(edge.source === id ? 'memory.graph.why.mergedInto' : 'memory.graph.why.absorbed');
      default: return tr('memory.graph.why.conversation');
    }
  }

  /** What the memory `id` is linked to, strongest first: `[{ node, reasons }]`. */
  function links(graph, id) {
    const byId = new Map(graph.nodes.map((node) => [node.id, node]));
    const found = new Map();
    for (const e of graph.edges) {
      if (e.source !== id && e.target !== id) continue;
      const other = byId.get(e.source === id ? e.target : e.source);
      if (!other) continue;
      if (!found.has(other.id)) found.set(other.id, { node: other, reasons: [], weight: 0 });
      const entry = found.get(other.id);
      entry.reasons.push(reason(e, id));
      entry.weight += e.weight;
    }
    return [...found.values()].sort((a, b) => b.weight - a.weight || b.node.rank - a.node.rank);
  }

  function shape(node, r) {
    const group = groupOf(node);
    if (group === 'about') return svg('circle', { r, class: 'mg-shape' });
    const side = r * 1.7;
    const rect = svg('rect', { x: -side / 2, y: -side / 2, width: side, height: side, rx: 1.5, class: 'mg-shape' });
    if (group === 'procedures') rect.setAttribute('transform', 'rotate(45)');
    return rect;
  }

  /** A legend mark like the one in the picture. */
  function swatch(group) {
    const s = svg('svg', { viewBox: '-8 -8 16 16', width: 14, height: 14, class: `mg-swatch g-${group}`, 'aria-hidden': 'true' });
    s.append(shape({ kind: group === 'episodes' ? 'episode' : group === 'procedures' ? 'procedure' : 'fact' }, group === 'about' ? 5.5 : 5));
    return s;
  }

  function lineSample(kind) {
    const s = svg('svg', { viewBox: '0 0 22 10', width: 22, height: 10, 'aria-hidden': 'true' });
    s.append(svg('line', { x1: 1, y1: 5, x2: DIRECTED.includes(kind) ? 15 : 21, y2: 5, class: `mg-edge k-${kind}` }));
    if (DIRECTED.includes(kind)) s.append(svg('path', { d: 'M14 1.5 L21 5 L14 8.5 Z', class: 'mg-arrow' }));
    return s;
  }

  // The part of the picture in view, and whether it follows the memories as they settle, kept
  // across redraws like `placed`.
  let lastView = null;
  let lastSelected = null;

  function element(graph, opts = {}) {
    const { nodes, edges } = graph;
    const root = el('div', 'cedar-mgraph');
    const index = new Map(nodes.map((node, i) => [node.id, i]));
    const { pos, known } = start(nodes, edges);
    nodes.forEach((node, i) => placed.set(node.id, pos[i]));
    const sim = forces(nodes, edges, pos);
    // A picture seen before only settles what is new in it; a new one unfolds from the middle.
    if (known < nodes.length) sim.heat(known ? 0.35 : 1);
    if (calm()) sim.settle();
    let selected = index.has(opts.selected) ? opts.selected : null;

    // -- the legend: what the marks and lines mean, and switches for each --------------------
    const legend = el('div', 'cedar-mgraph-legend');
    const toggle = (key, label, sample) => {
      const b = el('button', 'cedar-mgraph-key');
      b.type = 'button';
      b.append(sample, el('span', '', label));
      b.setAttribute('aria-pressed', String(!hidden.has(key)));
      b.addEventListener('click', () => {
        if (hidden.has(key)) hidden.delete(key);
        else hidden.add(key);
        b.setAttribute('aria-pressed', String(!hidden.has(key)));
        filter();
        // What is left closes up around what went.
        warm(0.4);
      });
      return b;
    };
    const marks = el('div', 'cedar-mgraph-keys');
    for (const group of GROUPS) {
      const count = nodes.filter((node) => groupOf(node) === group).length;
      if (count) marks.append(toggle(`g:${group}`, `${tr(`memory.view.${group}`)} ${count}`, swatch(group)));
    }
    const lines = el('div', 'cedar-mgraph-keys');
    for (const kind of EDGE_KINDS) {
      if (edges.some((e) => e.kind === kind)) lines.append(toggle(`e:${kind}`, tr(`memory.graph.edge.${kind}`), lineSample(kind)));
    }
    legend.append(marks, lines);

    // -- the picture ---------------------------------------------------------------------------
    const stage = el('div', 'cedar-mgraph-stage');
    const picture = svg('svg', { class: 'cedar-mgraph-svg', role: 'group', preserveAspectRatio: 'xMidYMid meet' });
    picture.setAttribute('aria-label', tr('memory.graph.label', { nodes: nodes.length, edges: edges.length }));
    if (!calm() && !known) {
      picture.classList.add('arriving');
      // Only once: a mark the legend shows again later should not grow in again.
      setTimeout(() => picture.classList.remove('arriving'), 1500);
    }

    // How many of the picture's units one pixel is. Marks, arrowheads and names are drawn at
    // their own size however far the picture is zoomed out, and grow when it is zoomed in.
    let box = { width: 0, height: 0 };
    let size = 1;
    let mark = 1;
    /** The whole of what is shown, with room around it; a handful sit in the middle at their own size. */
    function bounds() {
      // Room for the marks, which keep their size on screen, so more of it when zoomed out.
      const pad = 28 * size;
      let x0 = Infinity; let y0 = Infinity; let x1 = -Infinity; let y1 = -Infinity;
      nodes.forEach((node, i) => {
        if (!shown(node)) return;
        x0 = Math.min(x0, pos[i].x); x1 = Math.max(x1, pos[i].x);
        y0 = Math.min(y0, pos[i].y); y1 = Math.max(y1, pos[i].y);
      });
      if (x0 === Infinity) { x0 = 0; x1 = 0; y0 = 0; y1 = 0; }
      const w = Math.max(x1 - x0 + 2 * pad, 560);
      const h = Math.max(y1 - y0 + 2 * pad, 340);
      return { x: (x0 + x1) / 2 - w / 2, y: (y0 + y1) / 2 - h / 2, w, h };
    }
    // `view` is drawn; `goal` is where it is gliding to. While `follow` holds, the goal is the
    // whole picture, and it keeps it in frame as it settles; moving the picture by hand ends that.
    let follow = lastView ? lastView.follow : true;
    let fit = bounds();
    let view = lastView ? { ...lastView.view } : { ...fit };
    let goal = { ...view };
    const remember = () => { lastView = { view: { ...goal }, follow }; };

    let lit = null;
    let pointed = null;

    const edgeLayer = svg('g');
    const nodeLayer = svg('g');
    const labelLayer = svg('g', { class: 'mg-labels', 'aria-hidden': 'true' });
    const edgeEls = edges.map((e) => {
      const line = svg('line', { class: `mg-edge k-${e.kind}` });
      line.style.strokeWidth = String(1 + Math.min(e.weight - 1, 3) * 0.6);
      edgeLayer.append(line);
      return line;
    });
    const arrowEls = edges.map((e) => {
      if (!DIRECTED.includes(e.kind)) return null;
      const head = svg('path', { d: 'M-6 -3 L0 0 L-6 3 Z', class: 'mg-arrow' });
      edgeLayer.append(head);
      return head;
    });
    // A drag of a mark moves it, and what it is linked to follows; a press without a drag
    // chooses it (in `drop`).
    let held = null;
    const nodeEls = nodes.map((node, i) => {
      const r = radius(node);
      const g = svg('g', { class: `mg-node g-${groupOf(node)}`, tabindex: 0, role: 'button' });
      if (!isActive(node)) g.classList.add('inactive');
      g.setAttribute('aria-label', `${tr(`memory.kind.${node.kind}`)}: ${node.text}`);
      // The mark itself, in a group of its own so it can grow under the pointer.
      const body = svg('g', { class: 'mg-body' });
      // A target bigger than the mark.
      body.append(svg('circle', { r: r + 6, class: 'mg-hit' }));
      if (node.pinned) body.append(svg('circle', { r: r + 3.5, class: 'mg-pin' }));
      body.append(shape(node, r));
      g.append(body);
      // One after another, in the order the server sent them.
      g.style.setProperty('--mg-delay', `${Math.min(i, 120) * 6}ms`);
      g.addEventListener('pointerenter', () => { if (!held) point(node.id); });
      g.addEventListener('pointerleave', () => { if (!held) point(null); });
      g.addEventListener('focus', () => point(node.id));
      g.addEventListener('blur', () => point(null));
      g.addEventListener('pointerdown', (ev) => {
        if (ev.button !== 0) return;
        ev.stopPropagation();
        held = { i, id: ev.pointerId, x: ev.clientX, y: ev.clientY, moved: false };
        picture.setPointerCapture(ev.pointerId);
      });
      g.addEventListener('keydown', (ev) => {
        if (ev.key !== 'Enter' && ev.key !== ' ') return;
        ev.preventDefault();
        select(node.id);
      });
      nodeLayer.append(g);
      return g;
    });
    picture.append(edgeLayer, nodeLayer, labelLayer);

    /** Put every mark, line and name where the forces have them now. */
    function render() {
      nodes.forEach((node, i) => nodeEls[i].setAttribute('transform', `translate(${pos[i].x} ${pos[i].y}) scale(${mark})`));
      edges.forEach((e, i) => {
        const a = pos[index.get(e.source)];
        const b = pos[index.get(e.target)];
        let x = b.x;
        let y = b.y;
        if (arrowEls[i]) {
          // Stop at the edge of the mark, where the arrowhead goes.
          const d = Math.hypot(b.x - a.x, b.y - a.y) || 1;
          const back = (radius(nodes[index.get(e.target)]) + 2) * mark;
          x = b.x - ((b.x - a.x) / d) * back;
          y = b.y - ((b.y - a.y) / d) * back;
          const turn = (Math.atan2(b.y - a.y, b.x - a.x) * 180) / Math.PI;
          arrowEls[i].setAttribute('transform', `translate(${x} ${y}) rotate(${turn}) scale(${mark})`);
        }
        const line = edgeEls[i];
        line.setAttribute('x1', a.x);
        line.setAttribute('y1', a.y);
        line.setAttribute('x2', x);
        line.setAttribute('y2', y);
      });
      if (lit !== null) light(lit);
      if (pointed !== null) placeTip(pointed);
    }

    function setView() {
      picture.setAttribute('viewBox', `${view.x} ${view.y} ${view.w} ${view.h}`);
      size = box.width && box.height ? Math.max(1, view.w / box.width, view.h / box.height) : 1;
      // A crowded picture gets smaller marks.
      mark = size * (nodes.length > 150 ? 0.7 : 1);
    }

    // -- the frame loop: the forces, and the view gliding to its goal ----------------------------
    let frame = 0;
    let seen = false;
    let waited = 0;
    function step() {
      frame = 0;
      // A redraw replaced this picture, or it never made it onto the page: stop.
      if (root.isConnected) seen = true;
      else if (seen || (waited += 1) > 300) return;
      const moving = !sim.settled();
      if (moving) sim.tick();
      if (follow) goal = (fit = bounds());
      // Ease toward the goal; close enough is there.
      let gliding = false;
      for (const k of ['x', 'y', 'w', 'h']) {
        const d = goal[k] - view[k];
        if (Math.abs(d) > 0.05 * size) { view[k] += d * 0.16; gliding = true; } else view[k] = goal[k];
      }
      setView();
      render();
      if (moving || gliding || held || !seen) wake();
      else remember();
    }
    function wake() {
      if (!frame) frame = requestAnimationFrame(step);
    }
    function warm(a) {
      sim.heat(a);
      if (calm() && !held) {
        sim.settle();
        if (follow) goal = (fit = bounds());
        view = { ...goal };
        setView();
        render();
        remember();
      } else wake();
    }
    /** Glide to `to`; with reduced motion, go straight there. */
    function glide(to) {
      goal = to;
      if (calm()) { view = { ...goal }; setView(); render(); remember(); } else wake();
    }

    const tip = el('div', 'cedar-mgraph-tip');
    tip.hidden = true;
    const zoom = el('div', 'cedar-mgraph-zoom');
    const zoomButton = (label, content, fn) => {
      const b = el('button', 'cedar-mgraph-zoom-btn');
      b.type = 'button';
      b.append(content);
      b.title = label;
      b.setAttribute('aria-label', label);
      b.addEventListener('click', fn);
      zoom.append(b);
      return b;
    };
    const zoomed = (from, factor, cx = from.x + from.w / 2, cy = from.y + from.h / 2) => {
      const w = Math.min(Math.max(from.w * factor, fit.w / 12), fit.w * 2.5);
      const f = w / from.w;
      return { x: cx - (cx - from.x) * f, y: cy - (cy - from.y) * f, w, h: from.h * f };
    };
    zoomButton(tr('memory.graph.zoomIn'), '+', () => { follow = false; glide(zoomed(goal, 1 / 1.4)); });
    zoomButton(tr('memory.graph.zoomOut'), '−', () => { follow = false; glide(zoomed(goal, 1.4)); });
    zoomButton(tr('memory.graph.fit'), icon('fit'), () => { follow = true; glide(fit = bounds()); });
    // Full window: the picture, its legend and the chosen memory over the whole app window.
    // Not the browser's full screen, which the desktop app's web view does not offer and which
    // would end each time choosing a memory draws the picture again.
    const expand = zoomButton('', '', () => setExpanded(!expanded));
    expand.classList.add('cedar-mgraph-expand');
    const setExpanded = (on) => {
      expanded = on;
      root.classList.toggle('expanded', on);
      document.documentElement.classList.toggle('cedar-mgraph-open', on);
      const label = tr(on ? 'memory.graph.collapse' : 'memory.graph.expand');
      expand.title = label;
      expand.setAttribute('aria-label', label);
      expand.setAttribute('aria-pressed', String(on));
      expand.replaceChildren(icon(on ? 'collapse' : 'expand'));
      // The picture's size changes; the ResizeObserver redraws it at the new one.
    };
    setExpanded(expanded);
    stage.append(picture, zoom, tip);

    // -- what is shown, and what is lit ---------------------------------------------------------
    function shown(node) { return !hidden.has(`g:${groupOf(node)}`); }
    const edgeShown = (e) => !hidden.has(`e:${e.kind}`) && shown(nodes[index.get(e.source)]) && shown(nodes[index.get(e.target)]);

    function filter() {
      nodes.forEach((node, i) => {
        const on = shown(node);
        nodeEls[i].style.display = on ? '' : 'none';
        // What is hidden neither pushes nor pulls.
        sim.active[i] = on ? 1 : 0;
      });
      edges.forEach((e, i) => {
        edgeEls[i].style.display = edgeShown(e) ? '' : 'none';
        if (arrowEls[i]) arrowEls[i].style.display = edgeEls[i].style.display;
      });
      light(selected);
    }

    /** Light up `id` and what it is linked to, with names; `null` lights everything evenly. */
    function light(id) {
      lit = id;
      labelLayer.replaceChildren();
      labelLayer.style.fontSize = `${10.5 * size}px`;
      labelLayer.style.strokeWidth = String(3 * size);
      const on = id !== null && index.has(id) && shown(nodes[index.get(id)]);
      picture.classList.toggle('lit', on);
      const near = new Set(on ? [id] : []);
      edges.forEach((e, i) => {
        const hot = on && edgeShown(e) && (e.source === id || e.target === id);
        edgeEls[i].classList.toggle('hot', hot);
        arrowEls[i]?.classList.toggle('hot', hot);
        if (hot) near.add(e.source === id ? e.target : e.source);
      });
      nodes.forEach((node, i) => {
        nodeEls[i].classList.toggle('hot', near.has(node.id));
        nodeEls[i].classList.toggle('sel', node.id === selected);
        nodeEls[i].classList.toggle('main', on && node.id === id);
        // Names for the memory itself and a few of its neighbours; the list below has them all.
        if (!near.has(node.id) || (node.id !== id && labelLayer.childElementCount >= 7)) return;
        // To the right of the mark, unless that runs off the picture or over another mark and
        // the left is free.
        const free = (dir) => !nodes.some((other, j) => j !== i && shown(other)
          && Math.abs(pos[j].y - pos[i].y) < 9 * size
          && (pos[j].x - pos[i].x) * dir > 0 && Math.abs(pos[j].x - pos[i].x) < 120 * size);
        const fits = (dir) => (dir > 0 ? pos[i].x + 150 * size < view.x + view.w : pos[i].x - 150 * size > view.x);
        const side = (free(1) && fits(1)) || !(free(-1) && fits(-1)) ? 1 : -1;
        const label = svg('text', { x: pos[i].x + side * (radius(node) * mark + 5 * size), y: pos[i].y + 3.5 * size });
        if (side < 0) label.setAttribute('text-anchor', 'end');
        if (node.id === id) label.setAttribute('class', 'main');
        label.textContent = short(node.text, 26);
        labelLayer.append(label);
      });
    }

    function placeTip(id) {
      const where = stage.getBoundingClientRect();
      const at = nodeEls[index.get(id)].getBoundingClientRect();
      const left = Math.min(Math.max(at.left + at.width / 2 - where.left - tip.offsetWidth / 2, 6), where.width - tip.offsetWidth - 6);
      let top = at.top - where.top - tip.offsetHeight - 6;
      if (top < 6) top = at.bottom - where.top + 6;
      tip.style.left = `${left}px`;
      tip.style.top = `${top}px`;
    }

    function point(id) {
      pointed = id;
      light(id ?? selected);
      if (id === null) { tip.hidden = true; return; }
      const node = nodes[index.get(id)];
      const head = el('div', 'head');
      head.append(swatch(groupOf(node)), el('span', '', tr(`memory.kind.${node.kind}`)));
      if (node.pinned) head.append(el('span', '', `· ${tr('memory.pinned')}`));
      const parts = [head, el('div', 'text', short(node.text, 180))];
      if (node.topics?.length) parts.push(el('div', 'meta', node.topics.join(' · ')));
      tip.replaceChildren(...parts);
      tip.hidden = false;
      placeTip(id);
    }

    /** Bring `id` into view if it is near the edge or out of it, keeping the zoom. */
    function reveal(id) {
      if (id === null || !index.has(id)) return;
      const p = pos[index.get(id)];
      const mx = goal.w * 0.18;
      const my = goal.h * 0.18;
      if (p.x > goal.x + mx && p.x < goal.x + goal.w - mx && p.y > goal.y + my && p.y < goal.y + goal.h - my) return;
      follow = false;
      glide({ ...goal, x: p.x - goal.w / 2, y: p.y - goal.h / 2 });
    }

    function select(id) {
      selected = id;
      lastSelected = id;
      light(id);
      reveal(id);
      opts.onSelect?.(id);
    }

    // -- moving the picture, and the marks in it ------------------------------------------------
    const scale = () => Math.max(view.w / (box.width || 1), view.h / (box.height || 1));
    /** A point on the screen, in the picture's units. */
    const toPicture = (cx, cy) => {
      const where = picture.getBoundingClientRect();
      const s = scale();
      return { x: view.x + view.w / 2 + (cx - where.left - where.width / 2) * s, y: view.y + view.h / 2 + (cy - where.top - where.height / 2) * s };
    };
    // The picture gets its size once it is on the page, and a new one when the window changes.
    const measure = () => {
      const r = picture.getBoundingClientRect();
      box = { width: r.width, height: r.height };
      setView();
      render();
      wake();
    };
    if (typeof ResizeObserver !== 'undefined') new ResizeObserver(measure).observe(picture);
    let drag = null;
    picture.addEventListener('pointerdown', (ev) => {
      if (ev.target.closest('.mg-node') || ev.button !== 0) return;
      drag = { x: ev.clientX, y: ev.clientY, moved: false };
      picture.setPointerCapture(ev.pointerId);
    });
    picture.addEventListener('pointermove', (ev) => {
      if (held && ev.pointerId === held.id) {
        if (!held.moved && Math.abs(ev.clientX - held.x) + Math.abs(ev.clientY - held.y) <= 3) return;
        if (!held.moved) {
          held.moved = true;
          picture.classList.add('dragging');
          tip.hidden = true;
          pointed = null;
          // The picture stops following, so it does not slide away under the pointer.
          follow = false;
          goal = { ...view };
          sim.target = 0.25;
          sim.heat(0.25);
        }
        const p = toPicture(ev.clientX, ev.clientY);
        pos[held.i].fx = p.x;
        pos[held.i].fy = p.y;
        light(nodes[held.i].id);
        wake();
        return;
      }
      if (!drag) return;
      const s = scale();
      const mx = ev.clientX - drag.x;
      const my = ev.clientY - drag.y;
      if (Math.abs(mx) + Math.abs(my) > 3) drag.moved = true;
      follow = false;
      view.x -= mx * s;
      view.y -= my * s;
      goal = { ...view };
      drag.x = ev.clientX;
      drag.y = ev.clientY;
      setView();
      render();
      remember();
    });
    const drop = (ev) => {
      if (held && ev.pointerId === held.id) {
        const { i, moved } = held;
        held = null;
        picture.classList.remove('dragging');
        // The pointer is held by the picture, so the press is a click here, not on the mark.
        if (!moved) {
          if (ev.type === 'pointerup') select(nodes[i].id);
          return;
        }
        // Let go: it settles back among what it is linked to.
        pos[i].fx = null;
        pos[i].fy = null;
        sim.target = 0;
        light(selected);
        warm(0.2);
        return;
      }
      if (!drag) return;
      // A click on the background lets go of the selection.
      if (!drag.moved && ev.type === 'pointerup' && selected !== null) select(null);
      drag = null;
    };
    picture.addEventListener('pointerup', drop);
    picture.addEventListener('pointercancel', drop);
    // A pinch (which arrives as a wheel with Ctrl) zooms; a plain wheel scrolls the page as usual.
    picture.addEventListener('wheel', (ev) => {
      if (!ev.ctrlKey && !ev.metaKey) return;
      ev.preventDefault();
      const p = toPicture(ev.clientX, ev.clientY);
      follow = false;
      view = zoomed(view, ev.deltaY > 0 ? 1.15 : 1 / 1.15, p.x, p.y);
      goal = { ...view };
      setView();
      render();
      remember();
    }, { passive: false });

    filter();
    setView();
    render();
    // Chosen from the list beside the picture, which draws it again: glide to the new choice.
    if (selected !== lastSelected) {
      lastSelected = selected;
      if (!follow) reveal(selected);
    }
    wake();
    root.append(legend, stage);
    return root;
  }

  return { element, links, layout };
})();
