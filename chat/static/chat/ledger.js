'use strict';

// The layout of cedar-chat's page (/chat/): say on the left, show on the right. The conversation
// (prompts, Cedar's prose, its questions, the plan, and tool calls folded into one "Worked
// through N steps" line per run of steps) is a narrow column; everything a tool produced is a
// card on the stage beside it, grouped by turn. Until a conversation has a result there is no
// stage: the conversation is one centred column. Over the stage a bar stays in place: it folds the
// conversation away (the message box then sits under the results), shows one kind of result at
// a time, and opens the sources the turns read in a panel on the right, which a [n] in the text
// opens too, at its source. While Cedar works the bar says how far along it is.
//
// What Cedar made is what the reader came for, so on a narrow screen the stage is the page and
// the conversation is a sheet under it: closed, it is the message box with one line of what
// Cedar last said; opened by its handle, it takes the screen. It opens by itself when Cedar
// needs an answer (a plan to agree to, a call to allow) and for a reply that is only words; it
// closes by itself when the first result of the latest turn lands, unless the reader opened it.
//
// app.js holds everything else and calls the functions returned here. They use its
// globals (els, state, h, t, tr, note, fillStep, ...) freely: this file is loaded first, but
// nothing in it runs until app.js calls it.

(window.cedarLayouts ||= {}).ledger = (() => {
  const SPLIT_KEY = 'cedar-chat-v2-talk-width';
  const FOLD_KEY = 'cedar-chat-v3-folded';
  const SOURCES_KEY = 'cedar-chat-v3-sources-open';

  // -- a turn ------------------------------------------------------------------------------------

  /** The prompt as a note; the turn's notes go before its working line. */
  function startTurn(view, turn) {
    view.workEl = null;   // the fold around the open run of steps ("Worked through N steps")
    view.works = [];      // every fold of this turn, to close when it ends
    view.group = null;    // this turn's group of cards on the stage
    view.cardsEl = null;
    view.sourcesEl = null;
    const user = note('user', escapeHtml(tr('v3.you', { time: fmtTime(turn.created_at) })));
    if (turn.attachments?.length) user.lastChild.append(cedarAttach.chips(turn.attachments));
    if (cedarPrompt.has(turn.prompt)) {
      const text = h('div', 'md');
      text.append(cedarPrompt.render(turn.prompt, (code, lang) => h('div', '', codeBlock(code, lang)).firstChild));
      user.lastChild.append(text);
    } else {
      user.lastChild.append(document.createTextNode(turn.prompt));
    }
    cedarClarify.settle(els.notes); // this message answers any question still open above it
    els.notes.append(user);
    els.notes.append(view.workingEl);
    clearAlert(); // what the turn before could not do is no longer the latest news
  }

  function placeNote(view, el) {
    const follow = nearEnd(els.notes) || view === state.activeTurn;
    els.notes.insertBefore(el, view.workingEl);
    if (follow) els.notes.scrollTop = els.notes.scrollHeight;
    // Said while the conversation is folded away: its button shows that there is something to read.
    if (folded() && view === state.activeTurn && el.classList.contains('cedar')) els.foldDot.hidden = false;
  }

  // -- the stage: one card per tool call -----------------------------------------------------------

  /** The stage group for a turn, made when its first card lands. */
  function ensureGroup(view) {
    if (view.group) return view.group;
    const group = h('section', 'turn');
    group.dataset.turn = view.turn.id;
    const n = state.order.indexOf(view.turn.id) + 1;
    const head = h('div', 'turn-head');
    // The turn's number is for expert mode: the request it answers already names it.
    head.append(t('span', 'n dbg', tr('v3.turn', { n })), t('span', 'q', firstLine(view.turn.prompt).slice(0, 160)), t('span', 't', fmtTime(view.turn.created_at)));
    head.querySelector('.q').title = view.turn.prompt;
    group.append(head);
    const cards = h('div', 'turn-cards');
    group.append(cards);
    view.cardsEl = cards;
    // What the turn read goes in the sources panel, under the request it answers.
    const sources = h('section', 'side-turn');
    sources.dataset.turn = view.turn.id;
    view.sourcesEl = sources;
    // Turns are replayed side by side when a conversation opens, so a group goes after the groups of earlier turns.
    const laterView = state.order.slice(state.order.indexOf(view.turn.id) + 1).map((id) => state.views.get(id)).find((v) => v?.group?.isConnected);
    if (laterView) { els.stageBody.insertBefore(group, laterView.group); els.sourcesBody.insertBefore(sources, laterView.sourcesEl); }
    else { els.stageBody.append(group); els.sourcesBody.append(sources); }
    view.group = group;
    els.app.classList.add('has-results');
    renderSources(view);
    return group;
  }

  /** Put a card on the stage for `view`, following along if the reader was at the end. */
  function placeCard(view, card) {
    const follow = nearEnd(els.stage, 240) || view === state.activeTurn;
    ensureGroup(view);
    view.cardsEl.append(card);
    syncTabs();
    if (follow) els.stage.scrollTop = els.stage.scrollHeight;
    if (!narrow.matches || els.app.dataset.pane === 'stage') return;
    // The latest turn's result comes to the front, unless the reader opened the conversation
    // themselves or Cedar is waiting for them there; then the handle counts what landed.
    if (isLatest(view) && !sheet.byReader && !waitingOnReader()) setPane('stage');
    else { state.unseen++; updateTabs(); }
  }

  const isLatest = (view) => state.order[state.order.length - 1] === view.turn.id;

  /** Whether the running turn waits for the reader: its plan to agree to, or a call to allow. */
  const waitingOnReader = () => Boolean(state.activeTurn && [tr('v3.waitingOk'), tr('v3.waitingPlan')].includes(state.activeTurn.doing));

  /** Scroll the stage to a tool's card (opening a folded one) and flash it. */
  function focusCard(tool) {
    const card = tool.card;
    if (!card || card.hidden) return;
    if (narrow.matches) setPane('stage');
    if (card.classList.contains('tab-off')) showTab('all');
    if (card.classList.contains('trace') && !tool.open) {
      tool.open = true;
      card.classList.add('open');
      card.querySelector('.card-head')?.setAttribute('aria-expanded', 'true');
    }
    card.scrollIntoView({ block: 'center', behavior: narrow.matches ? 'auto' : 'smooth' });
    card.classList.remove('flash');
    requestAnimationFrame(() => card.classList.add('flash'));
  }

  // -- steps, folded -------------------------------------------------------------------------------

  /** Say on a fold whether its steps are showing: open, or while the run goes on. */
  function labelWork(work) {
    const open = work.classList.contains('open') || work.classList.contains('live');
    const sum = work.querySelector('.work-sum');
    sum.lastChild.textContent = tr(open ? 'v3.hide' : 'v3.show');
    sum.setAttribute('aria-expanded', String(open));
  }

  /** A step row for a tool call, in the conversation, that jumps to its card. */
  function addStep(view, tool) {
    if (!view.stepsEl) {
      const work = h('div', 'work live');
      const sum = h('button', 'work-sum');
      sum.type = 'button';
      sum.append(h('span', 'work-text'), t('span', 'work-toggle', ''));
      sum.addEventListener('click', () => {
        work.classList.toggle('open');
        labelWork(work);
      });
      const steps = h('div', 'steps');
      work.append(sum, steps);
      labelWork(work);
      work.cedarTools = [];
      view.stepsEl = steps;
      view.workEl = work;
      view.works.push(work);
      placeNote(view, work);
    }
    view.workEl.cedarTools.push(tool);
    tool.work = view.workEl;
    const row = h('button', 'step running');
    row.type = 'button';
    row.append(t('span', 'i', String(view.tools.length)), h('span', 'what'), t('span', 'ms', ''));
    row.addEventListener('click', () => focusCard(tool));
    tool.step = row;
    view.stepsEl.append(row);
    fillStep(tool);
    if (nearEnd(els.notes, 200) || view === state.activeTurn) els.notes.scrollTop = els.notes.scrollHeight;
  }

  const stepFilled = (tool) => { if (tool.work) updateWork(tool.work); };

  /** "Worked through 5 steps · searched twice, read 1 page, wrote 1 file", or what is running. */
  function updateWork(work) {
    const tools = work.cedarTools;
    const running = tools.find((tool) => tool.output === undefined);
    const text = work.querySelector('.work-text');
    if (running) { text.textContent = tr('v3.work.step', { n: tools.length, doing: toolText(running, false) }); return; }
    const n = (names) => tools.filter((tool) => names.includes(tool.name)).length;
    const times = (k, key) => (k === 0 ? '' : tr(key, { count: k }));
    const parts = [
      times(n(['web_search']), 'v3.work.searched'),
      times(n(['fetch_url', 'download_file', 'read_file', 'read_document']), 'v3.work.read'),
      times(n(['bash', 'run_python']), 'v3.work.ran'),
      times(n(['write_file', 'generate_pdf', 'generate_chart', 'generate_speech']), 'v3.work.wrote'),
      times(tools.filter((tool) => tool.is_error).length, 'v3.count.failed'),
    ].filter(Boolean);
    text.textContent = `${tr('v3.work.summary', { count: tools.length })}${parts.length ? ` · ${parts.join(', ')}` : ''}`;
  }

  /** The run is over: the folds close (a failure stays open, since it is worth reading). */
  function settleWork(view) {
    for (const work of view.works) {
      work.classList.remove('live');
      const failed = work.cedarTools.some((tool) => tool.is_error);
      work.classList.toggle('open', failed);
      labelWork(work);
      updateWork(work);
    }
  }

  // -- the plan, decisions and sources -------------------------------------------------------------

  /** The plan Cedar sent: editable while the run waits on it, a checklist once it is going. */
  function showPlan(view, data, awaiting) {
    const plan = cedarTrust.plan.parse(data);
    if (!plan) return;
    view.plan = plan;
    const el = cedarTrust.plan.element(plan, {
      awaiting: awaiting && !view.done,
      note: awaiting ? cedarTrust.plan.awaitingNote(plan) : tr('v3.plan.agreed'),
      onApprove: (steps) => approvePlan(view, steps),
    });
    if (view.planEl) view.planEl.replaceWith(el); else placeNote(view, el);
    view.planEl = el;
    view.stepsEl = null;
    if (awaiting && !view.done) setWorking(view, tr('v3.waitingPlan'));
  }

  /** The reader changed the steps before starting. */
  const planChanged = (view) => view.planEl.cedarPlan.setNote(tr('v3.plan.agreedChanges'));

  /** A card that waits for a decision (a suggested follow-up, a held call, what Cedar couldn't
   *  do) is a note in the conversation. */
  function placeDecision(view, card, heading, limitation) {
    const n = note('clarify', escapeHtml(heading), '');
    n.lastChild.append(card);
    placeNote(view, n);
    if (limitation) (view.limitNotes ||= []).push(n);
    view.stepsEl = null;
  }

  // -- the bar over the stage: one kind of result at a time -----------------------------------------

  const TABS = ['all', 'doc', 'results', 'files', 'pictures', 'steps'];
  let tab = 'all';

  /** Which tab a card belongs under. A card is redrawn as its call goes on, so this is asked each time. */
  function tabOf(card) {
    const is = (c) => card.classList.contains(c);
    return is('trace') ? 'steps' : is('doc') ? 'doc' : is('figures') ? 'pictures' : is('widget') ? 'results' : is('file') ? 'files' : 'steps';
  }

  /** The tabs for the kinds of result there are (none while there is only one kind), and the cards
   *  of the chosen one; a turn with none of that kind is left out. */
  function syncTabs() {
    const cards = [...els.stageBody.querySelectorAll('.card')].filter((c) => !c.hidden);
    const counts = {};
    for (const c of cards) counts[tabOf(c)] = (counts[tabOf(c)] || 0) + 1;
    const kinds = TABS.filter((k) => counts[k]);
    if (tab !== 'all' && !counts[tab]) tab = 'all';
    const shown = kinds.length > 1 ? ['all', ...kinds] : [];
    const had = [...els.stageTabs.children].map((b) => b.dataset.tab).join();
    if (had !== shown.join()) {
      const focused = els.stageTabs.contains(document.activeElement) ? document.activeElement.dataset.tab : null;
      els.stageTabs.textContent = '';
      for (const k of shown) {
        const b = h('button', 'stage-tab');
        b.type = 'button';
        b.dataset.tab = k;
        b.append(t('span', '', tr(`v3.tabs.${k}`)), t('span', 'count', ''));
        b.addEventListener('click', () => showTab(k));
        els.stageTabs.append(b);
      }
      if (focused) els.stageTabs.querySelector(`[data-tab="${focused}"]`)?.focus();
    }
    for (const b of els.stageTabs.children) {
      b.setAttribute('aria-pressed', String(b.dataset.tab === tab));
      b.lastChild.textContent = b.dataset.tab === 'all' ? '' : String(counts[b.dataset.tab]);
    }
    for (const c of els.stageBody.querySelectorAll('.card')) c.classList.toggle('tab-off', tab !== 'all' && tabOf(c) !== tab);
    for (const g of els.stageBody.children) g.classList.toggle('tab-off', !g.querySelector('.card:not(.tab-off):not([hidden])'));
  }

  function showTab(kind) {
    tab = kind;
    syncTabs();
    els.stage.scrollTop = 0;
  }

  // -- the sources panel ------------------------------------------------------------------------------

  /** What a turn read, the files it saved and how it ran: its part of the sources panel. */
  function renderSources(view) {
    syncTabs(); // called whenever a card of the turn was redrawn
    const part = view.sourcesEl;
    if (!part) return;
    part.textContent = '';
    const sources = view.sources = sourcesOf(view);
    // Which request this was, said only when the panel holds more than one (CSS).
    part.append(t('div', 'side-q', firstLine(view.turn.prompt).slice(0, 160)));
    if (sources.length) {
      part.append(t('div', 'label', tr('v3.sourcesCount', { count: sources.length })));
      part.append(cedarTrust.sources.element(sources, { onOpen: (s) => s.path && downloadFile(workspacePath(s.path)) }));
    }
    const files = [...new Set(view.tools.filter((tool) => FILE_TOOLS.has(tool.name) && tool.output !== undefined && !tool.is_error).map((tool) => workspacePath(tool.input?.path)).filter(Boolean))];
    if (files.length) {
      part.append(t('div', 'label', tr('v3.workspace')));
      const list = h('div', 'files');
      for (const path of files) {
        const b = t('button', '', path);
        b.type = 'button';
        b.title = tr('v3.downloadPath', { path });
        b.addEventListener('click', () => downloadFile(path, b));
        list.append(b);
      }
      part.append(list);
    }
    part.hidden = !sources.length && !files.length;
    // Where the work ran is said once, under the first turn, and again only when a turn was
    // different: the network was on, or the reader allowed something. Expert mode shows all.
    if (view.done) {
      const usual = state.order[0] !== view.turn.id && !view.approvalsGranted && (view.started?.sandbox?.network ?? 'none') === (state.views.get(state.order[0])?.started?.sandbox?.network ?? 'none');
      part.append(t('div', usual ? 'sandbox dbg' : 'sandbox', cedarTrust.sandbox.text(view.started, view.approvalsGranted)));
    }
    syncSources();
  }

  /** The Sources button counts what every turn read; with nothing read or saved there is no button. */
  function syncSources() {
    const parts = [...els.sourcesBody.children].filter((p) => !p.hidden);
    const n = els.sourcesBody.querySelectorAll('.cedar-source').length;
    els.sourcesBtn.hidden = !parts.length;
    els.sourcesCount.textContent = n ? String(n) : '';
    const open = !parts.length ? false : sourcesWanted;
    els.sourcesPanel.hidden = !open;
    els.sourcesBtn.setAttribute('aria-expanded', String(open));
  }

  let sourcesWanted = false; // whether the reader has the panel open (kept from one visit to the next)

  function openSources(on, { save = true, focus = false } = {}) {
    sourcesWanted = on;
    if (save) storage('set', SOURCES_KEY, on ? '1' : '0');
    const within = els.sourcesPanel.contains(document.activeElement);
    syncSources();
    if (on && focus && !els.sourcesPanel.hidden) els.sourcesClose.focus();
    if (!on && within) (els.sourcesBtn.hidden ? els.input : els.sourcesBtn).focus();
  }

  /** A [n] in Cedar's text was chosen: the panel opens at that source. (With Ctrl, Cmd or Shift
   *  held the link opens its page, as a link does.) Returns false once it has taken the click. */
  function showSource(view, source, e) {
    if (e && (e.metaKey || e.ctrlKey || e.shiftKey || e.altKey)) return true;
    const item = view?.sourcesEl?.querySelector(`.cedar-source[data-n="${Number(source.n)}"]`);
    if (!item) return true;
    openSources(true);
    for (const old of els.sourcesBody.querySelectorAll('.cedar-source.at')) old.classList.remove('at');
    item.classList.add('at');
    item.scrollIntoView({ block: 'center' });
    (item.querySelector('.cedar-source-title') || els.sourcesClose).focus({ preventScroll: true });
    return false;
  }

  // -- folding the conversation away -----------------------------------------------------------------

  const folded = () => els.app.classList.contains('folded') && els.app.classList.contains('has-results') && !narrow.matches;

  /** Folded, the results have the page and the message box sits under them. */
  function setFolded(on, save) {
    els.app.classList.toggle('folded', on);
    if (save) storage('set', FOLD_KEY, on ? '1' : '0');
    els.foldBtn.setAttribute('aria-pressed', String(on));
    const label = tr(on ? 'v3.fold.show' : 'v3.fold.hide');
    els.foldBtn.setAttribute('aria-label', label);
    els.foldBtn.title = label;
    if (!on) { els.foldDot.hidden = true; els.notes.scrollTop = els.notes.scrollHeight; }
  }

  // -- how far along the running turn is -------------------------------------------------------------

  /** "Step 2 of 4 · Compare prices" from the plan and the calls made for its steps; without a
   *  plan, what Cedar is doing. Nothing while it waits for the reader, or is done. */
  function updateProgress() {
    const view = state.activeTurn;
    const on = Boolean(view && view.group && !waitingOnReader());
    els.stageProgress.hidden = !on;
    if (!on) return;
    const steps = view.plan?.steps || [];
    const worked = steps.map((step) => view.tools.some((tool) => String(tool.stepId) === step.id));
    const at = worked.lastIndexOf(true);
    const bar = els.progressBar;
    if (steps.length > 1 && at >= 0) {
      const running = view.tools.some((tool) => String(tool.stepId) === steps[at].id && tool.output === undefined);
      els.progressText.textContent = tr('v3.progress.step', { n: at + 1, total: steps.length, title: steps[at].title });
      bar.classList.remove('unknown');
      bar.setAttribute('aria-valuemin', '0');
      bar.setAttribute('aria-valuemax', String(steps.length));
      bar.setAttribute('aria-valuenow', String(at + 1));
      bar.firstChild.style.width = `${Math.round(((at + (running ? 0.5 : 1)) / steps.length) * 100)}%`;
    } else {
      els.progressText.textContent = view.doing || tr('v3.thinking');
      bar.classList.add('unknown');
      for (const a of ['aria-valuemin', 'aria-valuemax', 'aria-valuenow']) bar.removeAttribute(a);
      bar.firstChild.style.width = '';
    }
  }

  // -- what a turn could not do ------------------------------------------------------------------------

  /** Calls to the outside (a search, a page, a store) that failed and were not made again with
   *  success: what the answer may be missing. A command that failed is part of working. */
  function failedLookups(view) {
    const same = (a, b) => a.name === b.name && JSON.stringify(a.input) === JSON.stringify(b.input);
    return view.tools.filter((tool) => tool.is_error && tool.output !== '' && !['bash', 'run_python', 'ask_user', 'computer'].includes(tool.name)
      && !view.tools.some((other) => other !== tool && other.output !== undefined && !other.is_error && same(other, tool)));
  }

  function clearAlert() {
    els.stageAlert.hidden = true;
    els.stageAlert.textContent = '';
  }

  /** Over the latest turn's results: that some lookups failed, where, and a way to ask again. */
  function showAlert(view) {
    clearAlert();
    const failed = isLatest(view) && view.group ? failedLookups(view) : [];
    if (!failed.length) return;
    const button = (label, onClick) => { const b = t('button', 'linkish', label); b.type = 'button'; b.addEventListener('click', onClick); return b; };
    els.stageAlert.append(
      t('span', 'alert-text', tr('v3.alert.failed', { count: failed.length })),
      button(tr('v3.alert.show'), () => focusCard(failed[0])),
      button(tr('v3.alert.retry'), () => { clearAlert(); sendMessage(tr('v3.alert.retryPrompt')); }),
    );
    const close = h('button', 'alert-close', '<svg viewBox="0 0 24 24" aria-hidden="true"><path fill="currentColor" stroke="none" d="M6.31 19.7 4.34 17.69 10.01 12 4.34 6.27 6.31 4.25 12.02 9.98 17.69 4.25 19.66 6.27 13.99 12 19.66 17.69 17.69 19.7 12.02 13.98Z"/></svg>');
    close.type = 'button';
    close.setAttribute('aria-label', tr('v3.close'));
    close.addEventListener('click', clearAlert);
    els.stageAlert.append(close);
    els.stageAlert.hidden = false;
  }

  // -- what a turn made, listed under what Cedar said --------------------------------------------------

  const CHEVRON = '<svg class="chev" viewBox="0 0 24 24" aria-hidden="true"><path fill="currentColor" stroke="none" d="M12.07 11.98 7.42 7.34 9.4 5.36 16.02 11.98 9.4 18.59 7.42 16.62Z"/></svg>';

  /** The report, cards and files of a turn, and its sources, each a button that shows it. */
  function madeList(view) {
    const made = view.tools.filter((tool) => tool.card && !tool.card.hidden && !tool.is_error && ['doc', 'widget', 'file', 'charts'].includes(cardKind(tool)));
    if (!made.length) return null;
    const list = h('ul', 'made');
    list.setAttribute('aria-label', tr('v3.made.label'));
    const row = (iconName, text, onClick) => {
      const b = h('button', 'made-row', icon(iconName));
      b.type = 'button';
      b.append(t('span', 'made-name', text));
      b.insertAdjacentHTML('beforeend', CHEVRON);
      b.addEventListener('click', onClick);
      const li = h('li', '');
      li.append(b);
      list.append(li);
    };
    for (const tool of made) {
      const name = cardKind(tool) === 'doc' ? String(tool.input.path).split('/').pop() : toolText(tool, true);
      row(cardKind(tool) === 'doc' ? 'doc' : TOOLS[tool.name]?.icon || 'tool', name, () => { if (folded()) setFolded(false, false); focusCard(tool); });
    }
    if (view.sources.length) row('globe', tr('v3.made.sources', { count: view.sources.length }), () => { openSources(true, { focus: true }); view.sourcesEl?.scrollIntoView({ block: 'start' }); });
    return list;
  }

  /** Under the answer: Read aloud (read-aloud.js puts it there), the trace, and "Show Cedar how". */
  function answerActions(view) {
    const acts = h('div', 'note-acts');
    const last = view.textNotes[view.textNotes.length - 1];
    const read = last?.querySelector(':scope > .cedar-read-btn');
    if (read) acts.append(read);
    acts.append(cedarTrace.button(view.turn.id), cedarActions.button(view.turn));
    return acts;
  }

  // -- the end of a turn ---------------------------------------------------------------------------

  /** A closing note goes where the turn's notes end. */
  const putClosing = (view, node, anchor) => (anchor?.isConnected ? els.notes.insertBefore(node, anchor) : els.notes.append(node));

  function closeTurn(view, event, anchor, put) {
    // What Cedar couldn't do, with its buttons, belongs after what it says about it: left where
    // the call was made, the answer written afterwards pushes it out of sight.
    for (const n of view.limitNotes || []) put(n);
    const acts = answerActions(view);
    const last = view.textNotes[view.textNotes.length - 1];
    if (last) last.append(acts); else put(acts);
    const made = madeList(view);
    if (made) put(made);
    if (view.usage.input || view.usage.output) put(note('usage', '', cedarTrust.cost.text(view.usage)));
    anchor?.remove();
    view.planEl?.cedarPlan.finish(event.type === 'run.completed');
    settleWork(view);
    renderSources(view);
    showAlert(view);
    // A reply that is only words is read in the conversation.
    if (narrow.matches && isLatest(view) && !view.group && els.app.dataset.pane !== 'talk') setPane('talk');
    if (folded() && isLatest(view) && !view.group) setFolded(false, false);
  }

  /** Once a watched turn is over, the stage rests on the top of its main result: the document it
   *  wrote, else its map, recipe, trip or stock card; a turn of searches and commands stays at the end. */
  function restOnResult(view) {
    els.notes.scrollTop = els.notes.scrollHeight;
    const main = view.tools.find((tool) => tool.card && cardKind(tool) === 'doc') || view.tools.find((tool) => tool.card && cardKind(tool) === 'widget');
    if (main) main.card.scrollIntoView({ block: 'start' });
  }

  function clearTurns() {
    els.notes.textContent = '';
    els.stageBody.textContent = '';
    els.sourcesBody.textContent = '';
    els.app.classList.remove('has-results');
    tab = 'all';
    syncTabs();
    syncSources();
    clearAlert();
    setFolded(storage('get', FOLD_KEY) === '1', false);
    sheet.byReader = false;
    sheet.waiting = false;
    setPane('talk');
  }

  // -- chrome --------------------------------------------------------------------------------------

  /** 128,397 → "128K" in the page's language. */
  function compactNumber(n) {
    try {
      return new Intl.NumberFormat(cedarI18n.locale, { notation: 'compact', maximumFractionDigits: n < 10_000 ? 1 : 0 }).format(n);
    } catch (e) {
      return String(n);
    }
  }

  /** The bar shows a short total ("128K tokens"); the split and the price are in its tooltip and
   *  in More › Run details. */
  // -- whether the conversation is kept encrypted (lock.js), said once under the message box --------

  const LOCK_ICON = '<svg viewBox="0 0 24 24" aria-hidden="true"><path fill="currentColor" stroke="none" d="M3.15 23.12V7.44H6.31V5.61Q6.31 3.21 7.97 1.54Q9.63 -.14 12 -.14Q14.37 -.14 16.03 1.54Q17.69 3.21 17.69 5.61V7.44H20.85V23.12ZM14.3 15.32Q14.3 14.37 13.62 13.7Q12.95 13.03 12 13.03Q11.04 13.03 10.37 13.7Q9.7 14.38 9.7 15.33Q9.7 16.28 10.38 16.95Q11.05 17.62 12 17.62Q12.96 17.62 13.63 16.95Q14.3 16.27 14.3 15.32ZM9.14 7.44H14.86V5.61Q14.86 4.41 14.03 3.55Q13.19 2.69 12 2.69Q10.8 2.69 9.97 3.55Q9.14 4.41 9.14 5.61Z"/></svg>';
  const OPEN_ICON = '<svg viewBox="0 0 24 24" aria-hidden="true"><path fill="currentColor" stroke="none" d="M3.15 23.12V7.44H14.86V5.61Q14.86 4.41 14.03 3.55Q13.19 2.69 12 2.69Q10.8 2.69 9.97 3.55Q9.14 4.41 9.14 5.61H6.31Q6.31 3.21 7.97 1.54Q9.63 -.14 12 -.14Q14.37 -.14 16.03 1.54Q17.69 3.21 17.69 5.61V7.44H20.85V23.12ZM14.3 15.32Q14.3 14.37 13.62 13.7Q12.95 13.03 12 13.03Q11.04 13.03 10.37 13.7Q9.7 14.38 9.7 15.33Q9.7 16.28 10.38 16.95Q11.05 17.62 12 17.62Q12.96 17.62 13.63 16.95Q14.3 16.27 14.3 15.32Z"/></svg>';
  let encNote = null;      // made at first use: h() is app.js's, loaded after this file
  let encWatched = false;

  /** Under the message box of an open conversation that has a turn:
   *  "Stored encrypted", or "Stored unencrypted" with a way to turn it on. Nothing while
   *  it isn't known, or this Cedar can't encrypt. */
  function placeEncryption(c) {
    const lock = typeof cedarLock === 'undefined' ? null : cedarLock;
    if (lock && !encWatched) { encWatched = true; lock.onChange(() => placeEncryption(state.current)); }
    const kind = lock?.encryption();
    if (!c || !kind || !state.order.length) { encNote?.remove(); return; }
    encNote ||= h('div', 'enc-note');
    if (encNote.dataset.kind !== kind) {
      encNote.dataset.kind = kind;
      encNote.replaceChildren();
      encNote.append(h('span', 'enc-icon', kind === 'on' ? LOCK_ICON : OPEN_ICON), t('span', '', tr(`lock.chat.${kind}`)));
      encNote.title = tr(`lock.chat.${kind}Title`);
      if (kind === 'off') {
        const turnOn = t('button', 'enc-turn-on', tr('lock.chat.turnOn'));
        turnOn.type = 'button';
        turnOn.addEventListener('click', () => lock.openSettings());
        encNote.append(t('span', 'enc-sep', '·'), turnOn);
      }
    }
    if (els.slip.lastElementChild !== encNote) els.slip.append(encNote);
  }

  function chromeChanged(c, total) {
    placeEncryption(c);
    const used = c && (total.input || total.output);
    const full = used ? cedarTrust.cost.text(total) : '';
    els.cost.textContent = used ? tr('v3.tokensShort', { n: compactNumber(total.input + total.output) }) : '';
    els.cost.title = full;
    els.costFull.textContent = full;
    els.runDetails.hidden = !c || !(full || els.when.textContent);
    // The bar says what Cedar is doing while it works, and that a reply failed. A finished or
    // stopped reply needs no label: the reply is there.
    const last = state.views.get(state.order[state.order.length - 1]);
    els.status.classList.toggle('idle', !state.activeTurn && last?.lastEvent !== 'run.failed');
    els.app.classList.toggle('no-model', Boolean(state.noModels));
    if (els.setupResume) els.setupResume.hidden = !state.noModels;
    // Cedar started waiting for the reader: the conversation comes up.
    const waiting = waitingOnReader();
    if (narrow.matches && waiting && !sheet.waiting && els.app.dataset.pane !== 'talk') setPane('talk');
    if (waiting && !sheet.waiting && folded()) setFolded(false, false);
    sheet.waiting = waiting;
    updateProgress();
    updateTabs();
  }

  // -- a narrow screen: the results are the page, the conversation a sheet ------------------------

  /** Whether the reader opened the conversation themselves (then results don't take it away),
   *  and whether Cedar was waiting for them when the chrome was last drawn. */
  const sheet = { byReader: false, waiting: false };

  /** 'stage': the results, with the sheet closed under them. 'talk': the conversation, open.
   *  Without results there is only the conversation. */
  function setPane(pane) {
    els.app.dataset.pane = pane === 'stage' && els.app.classList.contains('has-results') ? 'stage' : 'talk';
    if (els.app.dataset.pane === 'stage') { state.unseen = 0; sheet.byReader = false; }
    else els.notes.scrollTop = els.notes.scrollHeight;
    updateTabs();
  }

  /** The handle: closed, the line Cedar last said (or what it is doing) and "Conversation";
   *  open, "Results" with how many landed meanwhile. */
  function updateTabs() {
    const open = els.app.dataset.pane !== 'stage';
    els.sheetHandle.hidden = !els.app.classList.contains('has-results');
    els.sheetHandle.setAttribute('aria-expanded', String(open));
    els.sheetToggle.textContent = tr(open ? 'v3.tab.results' : 'v3.tab.conversation');
    let line = '';
    if (!open) {
      const said = [...els.notes.querySelectorAll('.note.cedar')].pop();
      line = state.activeTurn ? els.statusText.textContent : firstLine(said?.querySelector('.md')?.textContent || '').slice(0, 140);
    }
    els.sheetLine.textContent = line;
    els.stageBadge.hidden = !open || !state.unseen;
    els.stageBadge.textContent = state.unseen > 99 ? '99+' : String(state.unseen);
  }

  const narrowChanged = () => { if (!narrow.matches) { state.unseen = 0; updateTabs(); } };

  // -- the splitter --------------------------------------------------------------------------------

  const TALK_MIN = 300;
  const talkMax = () => Math.max(TALK_MIN, Math.min(720, window.innerWidth - 560));

  function setTalkWidth(px, save) {
    const w = Math.round(Math.min(talkMax(), Math.max(TALK_MIN, px)));
    document.documentElement.style.setProperty('--talk-w', `${w}px`);
    if (save) storage('set', SPLIT_KEY, String(w));
    sayTalkWidth(w);
  }

  /** Where the splitter stands, for a screen reader. */
  function sayTalkWidth(w) {
    const at = w ?? (parseInt(getComputedStyle(document.documentElement).getPropertyValue('--talk-w'), 10) || TALK_MIN);
    els.splitter.setAttribute('aria-valuemin', String(TALK_MIN));
    els.splitter.setAttribute('aria-valuemax', String(talkMax()));
    els.splitter.setAttribute('aria-valuenow', String(Math.min(at, talkMax())));
    els.splitter.setAttribute('aria-valuetext', `${Math.min(at, talkMax())} px`);
  }

  function bindSplitter() {
    const saved = Number(storage('get', SPLIT_KEY));
    if (saved) setTalkWidth(saved, false); else sayTalkWidth();
    let startX = 0;
    let startW = 0;
    els.splitter.addEventListener('pointerdown', (e) => {
      startX = e.clientX;
      startW = els.talk.getBoundingClientRect().width;
      els.splitter.setPointerCapture(e.pointerId);
      els.splitter.classList.add('active');
      els.app.classList.add('resizing');
    });
    els.splitter.addEventListener('pointermove', (e) => {
      if (!els.splitter.hasPointerCapture(e.pointerId)) return;
      setTalkWidth(startW + e.clientX - startX, false);
    });
    const end = (e) => {
      if (!els.splitter.hasPointerCapture(e.pointerId)) return;
      els.splitter.releasePointerCapture(e.pointerId);
      els.splitter.classList.remove('active');
      els.app.classList.remove('resizing');
      setTalkWidth(els.talk.getBoundingClientRect().width, true);
    };
    els.splitter.addEventListener('pointerup', end);
    els.splitter.addEventListener('pointercancel', end);
    els.splitter.addEventListener('dblclick', () => { document.documentElement.style.removeProperty('--talk-w'); storage('del', SPLIT_KEY); sayTalkWidth(); });
    els.splitter.addEventListener('keydown', (e) => {
      const width = els.talk.getBoundingClientRect().width;
      const to = { ArrowLeft: width - 24, ArrowRight: width + 24, Home: TALK_MIN, End: talkMax() }[e.key];
      if (to === undefined) return;
      e.preventDefault();
      setTalkWidth(to, true);
    });
    window.addEventListener('resize', () => {
      const w = parseInt(document.documentElement.style.getPropertyValue('--talk-w'), 10);
      if (w && w > talkMax()) setTalkWidth(w, false); else sayTalkWidth();
    });
  }

  // -- the conversations drawer --------------------------------------------------------------------

  const drawerOpen = () => !els.drawer.hidden;

  function openDrawer() {
    els.drawer.hidden = false;
    els.app.inert = true; // the page behind it is out of reach, for Tab and for a screen reader
    els.backdrop.hidden = false;
    els.chatsBtn.setAttribute('aria-expanded', 'true');
    renderRecents();
    (els.recents.querySelector('.conv.active') || els.recents.querySelector('.conv') || els.drawerClose).focus();
  }

  function closeDrawer() {
    if (els.drawer.hidden) return;
    const within = els.drawer.contains(document.activeElement);
    els.drawer.hidden = true;
    els.app.inert = false;
    if (within) els.chatsBtn.focus();
    els.backdrop.hidden = true;
    els.chatsBtn.setAttribute('aria-expanded', 'false');
  }

  /** The welcome screen's rail: the latest conversations, with when they were started. */
  function renderHomeRecents() {
    els.homeRecents.textContent = '';
    // Nothing to list yet: the rail gives its room back, and its links sit under the composer.
    els.app.classList.toggle('no-recents', !state.conversations.length);
    if (!state.conversations.length) return;
    for (const c of state.conversations.slice(0, 6)) {
      const a = h('a', 'home-conv');
      a.href = `#/c/${c.id}`;
      a.append(t('span', 'name', c.title || tr('v3.newChat')));
      const when = c.created_at ? new Date(c.created_at).toLocaleDateString(cedarI18n.locale, { weekday: 'short', day: 'numeric', month: 'short' }) : '';
      a.append(t('span', 'sub', [c.schedule_id ? tr('agents.badge') : null, when].filter(Boolean).join(' · ')));
      els.homeRecents.append(a);
    }
  }

  function bindLayout() {
    els.allChats.addEventListener('click', openDrawer);
    els.sheetHandle.addEventListener('click', () => {
      const open = els.app.dataset.pane === 'stage';
      setPane(open ? 'talk' : 'stage');
      sheet.byReader = open;
    });
    bindSplitter();
    updateTabs();
    sourcesWanted = storage('get', SOURCES_KEY) === '1';
    setFolded(storage('get', FOLD_KEY) === '1', false);
    els.foldBtn.addEventListener('click', () => setFolded(!els.app.classList.contains('folded'), true));
    els.sourcesBtn.addEventListener('click', () => openSources(els.sourcesPanel.hidden, { focus: true }));
    els.sourcesClose.addEventListener('click', () => openSources(false));
    els.sourcesPanel.addEventListener('keydown', (e) => { if (e.key === 'Escape') { e.stopPropagation(); openSources(false); } });
  }

  return {
    narrow: '(max-width: 800px)',
    key: (name) => `v3.${name}`,
    scrollers: () => ({ notes: els.notes, cards: els.stage }),
    startTurn, placeNote, placeCard, focusCard, addStep, stepFilled, documentFilled: () => {},
    showPlan, planChanged, placeDecision, renderSources, showSource, putClosing, closeTurn, restOnResult,
    chromeChanged, conversationsChanged: renderHomeRecents, clearTurns, setPane, updateTabs,
    openDrawer, closeDrawer, drawerOpen, narrowChanged, bindLayout,
  };
})();
