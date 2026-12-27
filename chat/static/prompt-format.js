'use strict';

// Code and quotes in what a person writes: ``` code blocks, `inline code` and > quoted lines.
//
// The message boxes show them as they are typed, without the characters that make them (skills.js
// draws the layer behind the box), and
// the sent message shows them set as code and as a quote. The text itself goes to the model as
// typed. Only these three are read, not the rest of Markdown: a prompt's `*` and `#` are mostly
// meant as they are.

const cedarPrompt = (() => {
  const OPEN = /^ {0,3}(`{3,})([^`]*)$/;
  // Not `>50%` or `>= 3`: that is a comparison, and as a quote it would lose its sign.
  const QUOTE = /^ {0,3}>(?![\d=])/;
  // What makes a line a quote, `>>` for a quote in a quote included.
  const MARKER = /^ {0,3}(?:>(?![\d=]) ?)+/;
  // As many backticks close it as opened it, on the same line.
  const INLINE = /(?<!`)(`+)(?!`)([^\n]*?[^`\n])\1(?!`)/g;

  /**
   * The text in order, cut at line starts into `{ type: 'text' | 'code' | 'quote', start, end }`;
   * `end` is after the last line's break. Code also has `lang`, `from` and `to` (what is between
   * the fences) and `closed`, with `fence` where the closing line starts:
   * without one a block goes on to the end of the text.
   */
  function blocks(text) {
    const out = [];
    let code = null;   // the open code block
    let ticks = 0;
    let at = 0;
    while (at < text.length) {
      const br = text.indexOf('\n', at);
      const stop = br < 0 ? text.length : br;
      const end = br < 0 ? stop : br + 1;
      const line = text.slice(at, stop);
      const last = out[out.length - 1];
      const open = code ? null : OPEN.exec(line);
      if (code) {
        code.end = end;
        const close = /^ {0,3}(`{3,})\s*$/.exec(line);
        if (close && close[1].length >= ticks) {
          code.to = Math.max(code.from, at - 1);
          code.closed = true;
          code.fence = at;
          code = null;
        } else {
          code.to = stop;
        }
      } else if (open) {
        ticks = open[1].length;
        code = { type: 'code', start: at, end, lang: open[2].trim().split(/\s/)[0], from: end, to: end, closed: false };
        out.push(code);
      } else {
        const type = QUOTE.test(line) ? 'quote' : 'text';
        if (last?.type === type) last.end = end;
        else out.push({ type, start: at, end });
      }
      at = end;
    }
    return out;
  }

  /** The inline code of a piece of text: `{ start, end, ticks, code }`, its backticks (`ticks` on each side) included. */
  function inlineCode(text) {
    return [...text.matchAll(INLINE)].map((m) => ({ start: m.index, end: m.index + m[0].length, ticks: m[1].length, code: m[2] }));
  }

  /** Whether the text has any code or quote. */
  function has(text) {
    return /[`>]/.test(text) && blocks(text).some((b) => b.type !== 'text' || inlineCode(text.slice(b.start, b.end)).length > 0);
  }

  /** Whether the caret is in a code block still open there, where Enter starts a new line. */
  function inCode(textarea) {
    const last = blocks(textarea.value.slice(0, textarea.selectionStart)).pop();
    return last?.type === 'code' && !last.closed;
  }

  /** Whether this keydown sends the message: Enter, but in a code block only with Ctrl or Cmd. */
  function sends(e) {
    if (e.key !== 'Enter' || e.shiftKey || e.isComposing) return false;
    return e.ctrlKey || e.metaKey || !inCode(e.target);
  }

  function span(className, ...children) {
    const e = document.createElement('span');
    e.className = className;
    e.append(...children);
    return e;
  }

  /**
   * The text as the layer behind a message box draws it: every character in its place, code and
   * quotes marked. The characters that make them (backticks, `>`) are still there, as the box has
   * them, but not seen. `plain(start, end)` returns the nodes of a stretch (skills.js colours the
   * commands in it).
   */
  function draw(text, plain) {
    const out = [];
    // A last line break still takes a line, as in the box; in an open code block it is code.
    const LINE = '\u200b';
    const mark = (start, end) => span('cedar-prompt-mark', text.slice(start, end));
    const inline = (start, end) => {
      const nodes = [];
      let at = start;
      for (const c of inlineCode(text.slice(start, end))) {
        const [from, to] = [start + c.start, start + c.end];
        nodes.push(...plain(at, from), span('cedar-prompt-code', mark(from, from + c.ticks), ...plain(from + c.ticks, to - c.ticks), mark(to - c.ticks, to)));
        at = to;
      }
      return [...nodes, ...plain(at, end)];
    };
    let open = false;   // the text ends in a code block without its closing fence
    for (const b of blocks(text)) {
      open = b.type === 'code' && !b.closed;
      const line = b.end === text.length && (open || !text.endsWith('\n')) ? LINE : '';
      if (b.type === 'code') {
        // While the opening line is being typed its backticks show: the language may follow.
        const typing = text[b.from - 1] !== '\n';
        const ticks = typing ? b.start : b.start + /^ *`+/.exec(text.slice(b.start, b.from))[0].length;
        const close = b.closed ? b.fence : b.end;
        const classes = `cedar-prompt-block${typing || b.lang ? '' : ' unnamed'}${b.closed ? ' closed' : ''}`;
        out.push(span(classes, mark(b.start, ticks), span(typing ? '' : 'cedar-prompt-lang', text.slice(ticks, b.from)), ...plain(b.from, close), mark(close, b.end), line));
      } else if (b.type === 'quote') {
        const nodes = [];
        for (let at = b.start; at < b.end;) {
          const br = text.indexOf('\n', at);
          const end = br < 0 || br >= b.end ? b.end : br + 1;
          const from = at + MARKER.exec(text.slice(at, end))[0].length;
          nodes.push(mark(at, from), ...inline(from, end));
          at = end;
        }
        out.push(span('cedar-prompt-quote', ...nodes, line));
      } else {
        out.push(...inline(b.start, b.end), line);
      }
    }
    if (text.endsWith('\n') && !open) out.push(LINE);
    return out;
  }

  /** Replaces a stretch as if typed, so that undo takes it back. */
  function retype(textarea, start, end, text) {
    textarea.setSelectionRange(start, end);
    if (document.execCommand(text ? 'insertText' : 'delete', false, text)) return;
    textarea.setRangeText(text, start, end, 'end');
    textarea.dispatchEvent(new Event('input', { bubbles: true }));
  }

  /**
   * The keys that would meet a quote's `>`, which isn't seen: a new line goes on with the quote,
   * or ends it when its line is empty, and Backspace at the start of a line takes it out of the
   * quote. For a keydown that doesn't send the message.
   */
  function edit(e) {
    const box = e.target;
    const caret = box.selectionStart;
    if (e.isComposing || e.defaultPrevented || !['Enter', 'Backspace'].includes(e.key) || e.ctrlKey || e.metaKey || e.altKey) return;
    if (e.key === 'Backspace' && caret !== box.selectionEnd) return;
    const text = box.value;
    const quote = blocks(text).find((b) => b.type === 'quote' && b.start < caret && caret <= b.end);
    const start = text.lastIndexOf('\n', caret - 1) + 1;
    if (!quote || start >= quote.end) return;   // the line after the quote
    const br = text.indexOf('\n', start);
    const line = text.slice(start, br < 0 ? text.length : br);
    const from = start + MARKER.exec(line)[0].length;
    if (e.key === 'Backspace') {
      if (caret !== from) return;
      retype(box, start, from, '');
    } else if (caret < from) {
      return;
    } else if (caret === box.selectionEnd && !line.slice(from - start).trim()) {
      retype(box, start, start + line.length, '');
    } else {
      retype(box, caret, box.selectionEnd, '\n> ');
    }
    e.preventDefault();
  }

  /** A sent message's text for the conversation; `codeBlock(code, lang)` returns a block's element. */
  function render(text, codeBlock, depth = 0) {
    text = text.replace(/\r\n?/g, '\n');
    const root = document.createDocumentFragment();
    const inline = (s) => {
      const nodes = [];
      let at = 0;
      for (const c of inlineCode(s)) {
        const code = document.createElement('code');
        code.textContent = c.code;
        nodes.push(s.slice(at, c.start), code);
        at = c.end;
      }
      return [...nodes, s.slice(at)];
    };
    for (const b of blocks(text)) {
      if (b.type === 'code') {
        root.append(codeBlock(text.slice(b.from, b.to), b.lang));
        continue;
      }
      // The blocks keep their own distance, so the empty lines around them go.
      const s = text.slice(b.start, b.end).replace(/^(?:[^\S\n]*\n)+|\s+$/g, '');
      if (!s) continue;
      if (b.type === 'quote' && depth < 8) {
        const quote = document.createElement('blockquote');
        quote.append(render(s.replace(/^ {0,3}> ?/gm, ''), codeBlock, depth + 1));
        root.append(quote);
      } else {
        const p = document.createElement('p');
        p.append(...inline(s));
        root.append(p);
      }
    }
    return root;
  }

  return { has, sends, edit, draw, render };
})();
