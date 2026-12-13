// The dashboard's plain pages (stage C, D-93, D-94).
//
// Rules this file keeps, which the server's tests check:
// - Every text from the kernel is set as text (`textContent`, text nodes):
//   no markup from a result, an argument or an event is ever interpreted,
//   and nothing but the kernel's fields draws a card.
// - Nothing runs on a timer. The page reads one stream of changes from its
//   server and asks for the status when a change arrives; when the stream
//   ends it says so and waits for the owner to reconnect.
// - A decision is never made here. A card's option and the release of the
//   kill switch are handed to `byleave`, which shows what the kernel
//   prepared and signs it (D-94); the card changes only when the kernel's
//   events say so.
'use strict';

const SESSION = 'byleave-session';

// The session comes once, in the fragment of the link's redirect. It is
// kept for the other pages of this address, and the fragment is cleared.
function takeSession() {
  const m = /^#session=([0-9a-f]+)$/.exec(location.hash);
  if (m) {
    localStorage.setItem(SESSION, m[1]);
    history.replaceState(null, '', location.pathname);
  }
  return localStorage.getItem(SESSION);
}

const session = takeSession();

// What this page may do, from `/api/me`: on a phone (the network mode,
// D-105), no decision; the desktop decides. A phone's name is kept, so a
// page that comes back to a refused session knows it was a phone's.
const PHONE = 'byleave-phone';
let me = { decisions: true };

async function readMe() {
  me = await api('/api/me');
  if (me.phone) localStorage.setItem(PHONE, me.phone);
  else localStorage.removeItem(PHONE);
  // Phones are paired and removed on the desktop only (D-104).
  document.getElementById('nav-phones').hidden = !me.decisions;
}

// A session the server no longer knows: a phone removed, or a desktop
// session that a newer link replaced.
function sessionEnded() {
  const phone = localStorage.getItem(PHONE);
  const box = document.getElementById('connection');
  box.className = 'disconnected';
  box.replaceChildren('No session');
  document.getElementById('main').replaceChildren(el('div', { class: 'notice' }, phone
    ? [el('p', {}, 'This phone is no longer paired.'),
      el('p', { class: 'muted' }, 'Pair it again from the desktop: ', el('code', {}, 'byleave dashboard'), ', then Phones.')]
    : el('p', {}, 'This session has ended. Open the dashboard again with ', el('code', {}, 'byleave dashboard'), '.')));
}

// -- drawing ---------------------------------------------------------------

// The characters that change the direction of text, shown as escapes, as
// the approval library does (D-97).
const DIRECTION = /[؜‎‏‪-‮⁦-⁩]/g;
function plain(v) {
  if (v === null || v === undefined) return '';
  const s = typeof v === 'string' ? v : JSON.stringify(v);
  return s.replace(DIRECTION, (c) => '\\u' + c.charCodeAt(0).toString(16).padStart(4, '0'));
}

// An element with text children only. `attrs` sets classes and handlers;
// no attribute takes the kernel's text.
function el(tag, attrs, ...children) {
  const e = document.createElement(tag);
  for (const [k, v] of Object.entries(attrs || {})) {
    if (k === 'class') e.className = v;
    else if (k.startsWith('on')) e.addEventListener(k.slice(2), v);
    else if (k === 'type' || k === 'name' || k === 'placeholder' || k === 'colspan') e.setAttribute(k, v);
  }
  for (const c of children.flat()) {
    if (c instanceof Node) e.append(c);
    else e.append(document.createTextNode(plain(c)));
  }
  return e;
}

// Text a model or the environment wrote: isolated from what is around it.
function text(v, tag = 'span') {
  return el(tag, { class: 'text' }, plain(v));
}

function short(id) {
  return id ? String(id).slice(0, 8) : '';
}

function goalLink(id) {
  if (!id) return el('span', { class: 'muted' }, '—');
  return el('button', { class: 'link id', type: 'button', onclick: () => go('goal', id) }, short(id));
}

function eventLink(id, label) {
  return el('button', { class: 'link id', type: 'button', onclick: () => go('event', id) }, label || short(id));
}

function dollars(micros) {
  return '$' + (Number(micros || 0) / 1e6).toFixed(2);
}

function limit(used, max, fmt = String) {
  return max === null || max === undefined ? `${fmt(used)} (no limit)` : `${fmt(used)} of ${fmt(max)}`;
}

function table(headings, rows) {
  return el('table', {},
    el('thead', {}, el('tr', {}, headings.map((h) => el('th', {}, h)))),
    el('tbody', {}, rows.length ? rows : [el('tr', {}, el('td', { colspan: String(headings.length), class: 'muted' }, 'None.'))]));
}

// -- the server ------------------------------------------------------------

async function api(path, options = {}) {
  const headers = { Authorization: 'Bearer ' + session };
  const init = { method: options.method || 'GET', cache: 'no-store', headers };
  if (options.body !== undefined) {
    headers['Content-Type'] = 'application/json';
    init.body = JSON.stringify(options.body);
  }
  const r = await fetch(path, init);
  const body = await r.json().catch(() => ({ error: r.statusText }));
  if (r.status === 401) sessionEnded();
  if (!r.ok) {
    const e = new Error(body.error || r.statusText);
    e.status = r.status;
    throw e;
  }
  return body;
}

let connected = false;

function setConnection(state, reason) {
  connected = state === 'connected';
  const box = document.getElementById('connection');
  box.className = connected ? 'connected' : 'disconnected';
  box.replaceChildren(connected ? 'Connected to the kernel' : 'Not connected');
  if (!connected) showDisconnected(state, reason);
}

function showDisconnected(state, reason) {
  const main = document.getElementById('main');
  const why = state === 'server'
    ? 'The dashboard\'s server is not answering.'
    : 'The kernel is not connected.';
  main.replaceChildren(el('div', { class: 'notice' },
    el('p', {}, why, ' Nothing on this page is current.'),
    reason ? el('p', { class: 'muted' }, text(reason)) : '',
    el('button', { type: 'button', onclick: reconnect }, 'Reconnect')));
}

async function reconnect() {
  if (streaming) {
    try { await api('/api/reconnect', { method: 'POST' }); } catch (e) { /* shown by the stream */ }
  } else {
    openStream();
  }
}

// One stream of changes from the server. A change asks for the view again;
// a burst of changes asks once more after the read under way.
let streaming = false;

async function openStream() {
  streaming = true;
  try {
    const r = await fetch('/api/events', { cache: 'no-store', headers: { Authorization: 'Bearer ' + session } });
    if (!r.ok) {
      if (r.status === 401) {
        streaming = false;
        sessionEnded();
        return;
      }
      const body = await r.json().catch(() => ({}));
      throw new Error(body.error || r.statusText);
    }
    const reader = r.body.pipeThrough(new TextDecoderStream()).getReader();
    let buffer = '';
    for (;;) {
      const { value, done } = await reader.read();
      if (done) break;
      buffer += value;
      let end;
      while ((end = buffer.indexOf('\n\n')) >= 0) {
        onFrame(buffer.slice(0, end));
        buffer = buffer.slice(end + 2);
      }
    }
    streaming = false;
    // A removed phone's stream ends: the next request says so.
    try { await api('/api/me'); } catch (e) { if (e.status === 401) return; }
    setConnection('server', null);
  } catch (e) {
    streaming = false;
    setConnection('server', e.message);
  }
}

function onFrame(frame) {
  let name = 'message';
  let data = '';
  for (const line of frame.split('\n')) {
    if (line.startsWith('event: ')) name = line.slice(7);
    else if (line.startsWith('data: ')) data += line.slice(6);
  }
  const value = data ? JSON.parse(data) : {};
  if (name === 'connected') {
    setConnection('connected');
    render();
  } else if (name === 'disconnected') {
    setConnection('kernel', value.reason);
  } else if (name === 'log') {
    changed(value);
  }
}

const listeners = new Set();
function changed(summary) {
  for (const l of listeners) l(summary);
  // The views with a form are not drawn again under the owner's typing.
  if (route.view === 'overview' || route.view === 'goal') refresh();
}

let reading = false;
let again = false;
async function refresh() {
  if (!connected) return;
  if (reading) { again = true; return; }
  reading = true;
  try {
    await draw();
  } finally {
    reading = false;
    if (again) { again = false; refresh(); }
  }
}

// -- views -----------------------------------------------------------------

let route = { view: 'overview', id: null };

function go(view, id) {
  route = { view, id: id || null };
  listeners.clear();
  render();
}

function render() {
  if (!connected) return;
  refresh();
}

async function draw() {
  const main = document.getElementById('main');
  try {
    let view;
    if (route.view === 'goal') view = await goalView(route.id);
    else if (route.view === 'event') view = await traceView(route.id);
    else if (route.view === 'log') view = logView();
    else if (route.view === 'new') view = await newGoalView();
    else if (route.view === 'kill') view = killView();
    else if (route.view === 'cancel') view = cancelView(route.id);
    else if (route.view === 'chat') view = await chatView();
    else if (route.view === 'phones') view = await phonesView();
    else view = await overview();
    if (connected) main.replaceChildren(view);
  } catch (e) {
    if (e.status === 503) return; // the stream says the kernel has gone
    main.replaceChildren(el('div', { class: 'notice' }, text(e.message)));
  }
}

// What the owner handed to `byleave` from this page, by escalation, and the
// last thing a hand-over or an action said: shown until the kernel's events
// change the view.
const handedOver = new Map();
let said = null;

function saying() {
  return said ? el('div', { class: said.bad ? 'notice' : 'note' }, text(said.text)) : '';
}

async function overview() {
  const s = await api('/api/status');
  const pending = new Set(s.escalations.map((e) => e.id));
  for (const id of handedOver.keys()) if (!pending.has(id)) handedOver.delete(id);
  return el('div', {},
    saying(),
    killSwitch(s.kill_switch),
    el('section', {}, el('h2', {}, 'Escalations waiting for you'),
      s.escalations.length
        ? el('div', { class: 'cards' }, s.escalations.map(card))
        : el('p', { class: 'muted' }, 'None.')),
    el('section', {}, el('h2', {}, 'Goals'), goalsTable(s.goals)),
    el('section', {}, el('h2', {}, 'Open roots'), rootsTable(s.open_roots || [], s.goals)),
    el('section', {}, el('h2', {}, 'Use today (UTC)'), daysTable(s.days || [])));
}

function killSwitch(reason) {
  return el('section', {}, el('h2', {}, 'Kill switch'),
    reason
      ? el('div', {},
        el('p', { class: 'kill engaged' }, 'Engaged: ', text(reason)),
        me.decisions
          ? el('p', {}, el('button', { type: 'button', onclick: () => handOver({ release: true }, 'the release of the kill switch') }, 'Release…'),
            ' ', el('span', { class: 'muted' }, 'Releasing it is a decision: it opens byleave, which signs it.'))
          : el('p', { class: 'muted' }, 'Releasing it is a decision: release it on the desktop.'))
      : el('div', {},
        el('p', { class: 'kill' }, 'Not engaged.'),
        el('p', {}, el('button', { type: 'button', onclick: () => go('kill') }, 'Engage…'))));
}

// A decision, handed to `byleave` in a window of its own (D-94). The page
// sends what is decided and nothing else.
async function handOver(body, what) {
  try {
    await api('/api/handover', { method: 'POST', body });
    if (body.escalation) handedOver.set(body.escalation, body.answer);
    said = { text: `byleave is open in a window of its own for ${what}. Confirm there; until you do, nothing is decided.` };
  } catch (e) {
    said = { text: e.message, bad: true };
  }
  refresh();
}

function goalsTable(goals) {
  return table(['Goal', 'Pack', 'Description', 'Status', 'Parent', 'Root', 'Filed under'],
    goals.map((g) => el('tr', {},
      el('td', {}, goalLink(g.id)),
      el('td', {}, text(g.pack)),
      el('td', {}, text(g.description)),
      el('td', {}, text(g.status), g.detail ? el('div', { class: 'muted' }, text(g.detail)) : ''),
      el('td', {}, goalLink(g.parent)),
      el('td', {}, goalLink(g.root)),
      el('td', {}, goalLink(g.under)))));
}

function rootsTable(roots, goals) {
  const status = new Map(goals.map((g) => [g.id, g.status]));
  return table(['Root', 'Description', 'State', 'Opened by', 'Goals under it', 'Spend', 'Model calls', 'Actions'],
    roots.filter((r) => r.open).map((r) => el('tr', {},
      el('td', {}, goalLink(r.id)),
      el('td', {}, text(r.description)),
      el('td', {}, r.open ? 'open' : 'closed'),
      el('td', {}, r.client ? text('client ' + r.client) : 'the owner'),
      el('td', {}, r.goals.length
        ? el('ul', {}, r.goals.map((g) => el('li', {}, goalLink(g), ' ', text(status.get(g) || ''))))
        : el('span', { class: 'muted' }, 'none')),
      el('td', {}, limit(r.used_spend_micros, r.budget_spend_micros, dollars)),
      el('td', {}, limit(r.used_model_calls, r.budget_model_calls)),
      el('td', {}, limit(r.used_actions, r.budget_actions)))));
}

function daysTable(days) {
  const scope = (s) => s === 'kernel' ? 'the installation' : s.startsWith('client:') ? 'client ' + s.slice(7) : 'pack ' + s;
  return table(['Scope', 'Spend', 'Model calls', 'Actions'],
    days.map((d) => el('tr', {},
      el('td', {}, text(scope(d.scope))),
      el('td', {}, limit(d.used_spend_micros, d.spend_micros, dollars)),
      el('td', {}, limit(d.used_model_calls, d.model_calls)),
      el('td', {}, limit(d.used_actions, d.actions)))));
}

// A pending escalation, drawn from its kind and its fields. Its options are
// offered as buttons; choosing one hands it to `byleave` (D-94).
const KINDS = { action: 'An action waits for your approval', question: 'A role asks you', review: 'Work failed its checks', task_failed: 'A task failed' };
const QUOTING = ['review', 'task_failed'];

function card(e) {
  const rows = [];
  const row = (label, value) => rows.push(el('dt', {}, label), el('dd', {}, value));
  if (e.tool) row('Tool', text(e.tool));
  if (e.class !== null && e.class !== undefined) row('Class', String(e.class));
  row('Pack', e.pack ? text(e.pack) : el('span', { class: 'muted' }, 'the kernel'));
  row('Role', text(e.role));
  row('Goal', goalLink(e.goal));
  if (e.arguments !== null && e.arguments !== undefined) row('Arguments', text(JSON.stringify(e.arguments, null, 2), 'pre'));
  if (e.basis) row('Basis', text(e.basis));
  const quoted = e.quoted || [];
  const oldQuoting = !quoted.length && QUOTING.includes(e.kind);
  return el('article', { class: 'card' },
    el('h3', {}, KINDS[e.kind] || ('Escalation: ' + plain(e.kind))),
    el('p', {}, el('span', { class: 'muted' }, 'The kernel asks: '), text(e.question)),
    oldQuoting ? el('p', { class: 'quoted-label' }, 'This question was logged before the kernel quoted a role\'s words apart: it holds words a role wrote.') : '',
    quoted.length
      ? el('div', { class: 'quoted' }, el('div', { class: 'quoted-label' }, 'A role\'s words, quoted'), quoted.map((q) => text(q, 'p')))
      : '',
    el('dl', {}, rows),
    choices(e),
    el('p', { class: 'muted' }, eventLink(e.id, 'Trace')));
}

function choices(e) {
  const options = e.options || [];
  if (!options.length) {
    return el('p', { class: 'muted' }, 'It has no options to choose from: answer it with ', el('code', {}, 'byleave answer'), '.');
  }
  // On a phone the options are shown, and chosen on the desktop (D-105).
  if (!me.decisions) {
    return el('div', { class: 'choices' },
      el('p', {}, 'Options: ', options.map((o, i) => [i ? ', ' : '', el('span', { class: 'option' }, plain(o))])),
      el('p', { class: 'note' }, 'Decide on the desktop.'));
  }
  const chosen = handedOver.get(e.id);
  return el('div', { class: 'choices' },
    el('p', {}, options.map((o) => el('button', { type: 'button', onclick: () => handOver({ escalation: e.id, answer: o }, `the answer \u201c${plain(o)}\u201d`) }, plain(o)))),
    chosen !== undefined
      ? el('p', { class: 'note' }, 'Handed to byleave: ', text(chosen), '. It waits for you there.')
      : el('p', { class: 'muted' }, 'A choice opens byleave in a window of its own. It shows what the kernel prepared and, with a device enrolled, Windows Hello asks you to confirm.'));
}

async function goalView(id) {
  const tree = await api('/api/tree?goal=' + encodeURIComponent(id));
  const log = await api('/api/search?limit=200&goal=' + encodeURIComponent(id));
  const g = tree.goal || {};
  const open = !['completed', 'failed', 'cancelled'].includes(g.status);
  return el('div', { class: 'tree' },
    saying(),
    el('h2', {}, 'Goal ', el('span', { class: 'id' }, plain(id))),
    open ? el('p', {}, el('button', { type: 'button', onclick: () => go('cancel', id) }, 'Cancel this goal…')) : '',
    goalNode(tree),
    el('h2', {}, 'Its events, and those of the goals beneath it'),
    eventsTable(log.events),
    log.more ? el('p', { class: 'muted' }, 'More events: search the log for this goal.') : '');
}

function goalNode(node) {
  const g = node.goal || {};
  return el('ul', {}, el('li', {},
    goalLink(g.id), ' ', text(g.status), ' ', text(g.description),
    node.tasks.length
      ? el('ul', {}, node.tasks.map((t) => el('li', {},
        'task ', text(t.item ?? ''), ' (', text(t.role), '): ', text(t.status), ' — ', text(t.brief),
        el('span', { class: 'muted' }, ` ${t.events} events`))))
      : '',
    node.goals.map(goalNode)));
}

function eventsTable(events) {
  return table(['Seq', 'Type', 'Actor', 'Goal', 'Payload'],
    events.map((e) => el('tr', {},
      el('td', {}, eventLink(e.id, String(e.seq))),
      el('td', {}, text(e.event_type)),
      el('td', {}, text(e.actor)),
      el('td', {}, goalLink(e.goal && e.goal.goal_id)),
      el('td', {}, text(JSON.stringify(e.payload), 'pre')))));
}

async function traceView(id) {
  const t = await api('/api/trace?event=' + encodeURIComponent(id));
  const effect = (node) => el('li', {},
    eventLink(node.event.id, String(node.event.seq)), ' ', text(node.event.event_type),
    node.effects.length ? el('ul', {}, node.effects.map(effect)) : '');
  return el('div', { class: 'tree' },
    el('h2', {}, 'Event ', text(t.event.event_type), ' ', el('span', { class: 'id' }, plain(t.event.id))),
    eventsTable([t.event]),
    el('h2', {}, 'Its causes, oldest first'),
    t.causes.length ? el('ol', {}, t.causes.map((c) => el('li', {}, eventLink(c.id, String(c.seq)), ' ', text(c.event_type)))) : el('p', { class: 'muted' }, 'None: it is a first event.'),
    el('h2', {}, 'What it caused'),
    t.effects.length ? el('ul', {}, t.effects.map(effect)) : el('p', { class: 'muted' }, 'Nothing.'),
    t.complete ? '' : el('p', { class: 'muted' }, 'Only part of what it caused is shown.'));
}

// The log, searched by type, goal and text. New events are counted while
// the page is open; the search runs when the owner asks.
function logView() {
  const results = el('div', {});
  const fresh = el('p', { class: 'muted' });
  let count = 0;
  listeners.add(() => { count += 1; fresh.replaceChildren(`${count} new events since this search.`); });
  const field = (name, placeholder) => el('input', { name, placeholder });
  const type = field('type', 'type, e.g. action.*');
  const goal = field('goal', 'goal id');
  const words = field('text', 'text');
  async function search(after) {
    const q = new URLSearchParams({ limit: '100' });
    if (type.value) q.set('type', type.value);
    if (goal.value) q.set('goal', goal.value);
    if (words.value) q.set('text', words.value);
    if (after) q.set('after', String(after));
    try {
      const r = await api('/api/search?' + q);
      count = 0;
      fresh.replaceChildren();
      const last = r.events.length ? r.events[r.events.length - 1].seq : null;
      results.replaceChildren(eventsTable(r.events),
        r.more ? el('button', { type: 'button', onclick: () => search(last) }, 'Next') : '');
    } catch (e) {
      results.replaceChildren(el('div', { class: 'notice' }, text(e.message)));
    }
  }
  const form = el('form', { class: 'search', onsubmit: (ev) => { ev.preventDefault(); search(); } },
    type, goal, words, el('button', { type: 'submit' }, 'Search'));
  search();
  return el('div', {}, el('h2', {}, 'Log'), form, fresh, results);
}

// A goal entered here: the human is its actor (FR-OWN-5). Filed under an
// open root, it counts toward that root's budgets.
async function newGoalView() {
  const s = await api('/api/status');
  const packs = (s.packs || []).map((p) => p.pack).filter((p) => p !== 'orchestrator');
  const roots = (s.open_roots || []).filter((r) => r.open);
  const description = el('textarea', { name: 'description', placeholder: 'What should be done' });
  const pack = el('select', { name: 'pack' },
    el('option', {}, 'Any: the orchestrator routes it, or the one pack'),
    packs.map((p) => el('option', {}, plain(p))));
  const under = el('select', { name: 'under' },
    el('option', {}, 'No open root'),
    roots.map((r) => el('option', {}, short(r.id) + ' ' + plain(r.description))));
  const project = el('input', { name: 'project', placeholder: 'project (optional)' });
  const result = el('div', {});
  async function enter(ev) {
    ev.preventDefault();
    if (!description.value.trim()) {
      result.replaceChildren(el('div', { class: 'notice' }, 'Say what the goal is.'));
      return;
    }
    const body = { description: description.value };
    if (pack.selectedIndex > 0) body.pack = packs[pack.selectedIndex - 1];
    if (under.selectedIndex > 0) body.under = roots[under.selectedIndex - 1].id;
    if (project.value.trim()) body.project = project.value.trim();
    try {
      const r = await api('/api/goals', { method: 'POST', body });
      description.value = '';
      result.replaceChildren(el('p', { class: 'note' }, 'Goal entered: ', goalLink(r.goal), '.'));
    } catch (e) {
      result.replaceChildren(el('div', { class: 'notice' }, text(e.message)));
    }
  }
  return el('div', {},
    el('h2', {}, 'New goal'),
    el('form', { class: 'act', onsubmit: enter },
      el('label', {}, 'Goal', description),
      el('label', {}, 'Pack', pack),
      el('label', {}, 'Filed under', under),
      el('label', {}, 'Project', project),
      el('p', {}, el('button', { type: 'submit' }, 'Enter the goal'))),
    result);
}

// The phones paired with the dashboard (D-104), on the desktop only. Adding
// one hands its pairing to `byleave`, which signs it; the server makes the
// code and gives it only in the answer to "Add a phone". The QR code and
// the link are shown once the kernel logs `phone.paired` for that name.
async function phonesView() {
  const list = el('div', {});
  const result = el('div', {});
  async function drawList() {
    const phones = await api('/api/phones');
    const shown = phones.filter((p) => !p.removed);
    list.replaceChildren(shown.length
      ? table(['Phone', 'Paired', 'State', ''], shown.map((p) => el('tr', {},
        el('td', {}, text(p.name)),
        el('td', {}, new Date(p.paired_at).toLocaleString()),
        el('td', {}, p.claimed ? 'In use' : 'Waiting for its code'),
        el('td', {}, el('button', { type: 'button', onclick: () => remove(p.name) }, 'Remove')))))
      : el('p', { class: 'muted' }, 'No phone is paired.'));
  }
  // Removing only takes access away: at once, with no prompt (D-104).
  async function remove(name) {
    try {
      await api('/api/phones/remove', { method: 'POST', body: { name } });
      result.replaceChildren(el('p', { class: 'note' }, 'Removed: ', text(name), '.'));
    } catch (e) {
      result.replaceChildren(el('div', { class: 'notice' }, text(e.message)));
    }
    drawList().catch(() => {});
  }
  const name = el('input', { name: 'name', placeholder: 'a name for the phone' });
  let waiting = null;
  async function add(ev) {
    ev.preventDefault();
    const wanted = name.value.trim();
    if (!wanted) {
      result.replaceChildren(el('div', { class: 'notice' }, 'Give the phone a name.'));
      return;
    }
    let r;
    try {
      r = await api('/api/phones/add', { method: 'POST', body: { name: wanted } });
    } catch (e) {
      result.replaceChildren(el('div', { class: 'notice' }, text(e.message)));
      return;
    }
    name.value = '';
    waiting = { name: wanted, code: r.code, link: r.link };
    // Until the kernel logs `phone.paired`, the pairing is not made. The
    // page runs nothing on a timer: it says what happens if it never comes.
    result.replaceChildren(el('p', { class: 'note' },
      'byleave is open in a window of its own to pair ', text(wanted),
      '. Confirm there; the QR code shows here once the pairing is signed. ',
      'If the window is closed without confirming, the pairing is not made and its code expires unused in 10 minutes.'));
  }
  // The QR code is the server's picture of the link; the code is its key.
  function paired(w) {
    const picture = el('img', {});
    picture.alt = 'QR code of the link below';
    picture.src = '/api/phones/qr?code=' + encodeURIComponent(w.code);
    result.replaceChildren(el('div', { class: 'pairing' },
      el('p', {}, 'Open this on ', text(w.name), ', valid for 10 minutes:'),
      el('div', { class: 'qr' }, picture),
      el('p', {}, el('code', { class: 'text' }, w.link))));
  }
  listeners.add(async (summary) => {
    if (summary.type === 'phone.paired' && waiting) {
      const w = waiting;
      try {
        const r = await api('/api/search?' + new URLSearchParams({ type: 'phone.paired', after: String(summary.seq - 1), limit: '1' }));
        const e = r.events[0];
        if (e && e.payload && e.payload.name === w.name && waiting === w) {
          waiting = null;
          paired(w);
        }
      } catch (e) { /* the list below says what the kernel has */ }
    }
    if (summary.type && summary.type.startsWith('phone.')) drawList().catch(() => {});
  });
  await drawList();
  return el('div', {},
    el('h2', {}, 'Phones'),
    el('p', { class: 'muted' }, 'A paired phone reads the dashboard over the private network, enters goals and engages the kill switch. It decides nothing: that stays here.'),
    list,
    el('h2', {}, 'Add a phone'),
    el('form', { class: 'act', onsubmit: add },
      el('label', {}, 'Name', name),
      el('p', {}, el('button', { type: 'submit' }, 'Add a phone'))),
    result);
}

// Engaging the kill switch decides nothing: it only stops (D-65).
function killView() {
  return reasonForm('Engage the kill switch', 'No action executes until it is released.', 'Engage',
    (reason) => api('/api/kill', { method: 'POST', body: { reason } }), 'The kill switch is engaged.');
}

function cancelView(id) {
  return reasonForm('Cancel goal ' + short(id), 'The goal and the goals beneath it are withdrawn.', 'Cancel the goal',
    (reason) => api('/api/cancel', { method: 'POST', body: { goal: id, reason } }), 'The goal is cancelled.');
}

function reasonForm(title, about, label, send, done) {
  const reason = el('input', { name: 'reason', placeholder: 'why' });
  const result = el('div', {});
  async function submit(ev) {
    ev.preventDefault();
    if (!reason.value.trim()) {
      result.replaceChildren(el('div', { class: 'notice' }, 'Give a reason: it is logged.'));
      return;
    }
    try {
      await send(reason.value.trim());
      said = { text: done };
      go('overview');
    } catch (e) {
      result.replaceChildren(el('div', { class: 'notice' }, text(e.message)));
    }
  }
  return el('div', {},
    el('h2', {}, title),
    el('p', { class: 'muted' }, about),
    el('form', { class: 'act', onsubmit: submit },
      el('label', {}, 'Reason', reason),
      el('p', {}, el('button', { type: 'submit' }, label), ' ',
        el('button', { type: 'button', onclick: () => go('overview') }, 'Back'))),
    result);
}

// -- the chat (D-90) -------------------------------------------------------
//
// The conversation is read from the log, so every page shows the same one
// (FR-OWN-1). What the owner and the chatbot say is drawn as text, in a
// bubble; a card is drawn only from the kernel's own events, and the
// escalations waiting are the kernel's cards, from the status (FR-OWN-3).
// Nothing the chatbot writes is ever drawn as a card or a button.

const CHAT_PAGE = 1000;

async function chatView() {
  listeners.clear();
  const s = await api('/api/status');
  const stream = el('div', { class: 'chat' });
  const waiting = el('div', {});
  let last = 0;
  // One read at a time; a change during a read asks for one more after it.
  let busy = false;
  let pending = false;
  async function more() {
    if (busy) { pending = true; return; }
    busy = true;
    try {
      for (;;) {
        const r = await api('/api/search?type=chat.*&limit=' + CHAT_PAGE + '&after=' + last);
        for (const e of r.events) {
          stream.append(turn(e));
          last = e.seq;
        }
        if (!r.more) break;
      }
    } finally {
      busy = false;
      if (pending) { pending = false; more().catch(() => {}); }
    }
  }
  async function cards() {
    const now = await api('/api/status');
    waiting.replaceChildren(now.escalations.length
      ? el('section', {}, el('h2', {}, 'Waiting for you'),
        el('div', { class: 'cards' }, now.escalations.map(card)))
      : '');
  }
  await more();
  await cards();
  listeners.add((change) => {
    const t = String(change.type || '');
    if (t.startsWith('chat.')) more().catch(() => {});
    if (t.startsWith('escalation.') || t.startsWith('action.')) cards().catch(() => {});
  });
  const words = el('textarea', { name: 'text', placeholder: s.chatbot ? 'Say something to the chatbot' : 'This installation has no chatbot' });
  const result = el('div', {});
  async function send(ev) {
    ev.preventDefault();
    const t = words.value.trim();
    if (!t) return;
    try {
      await api('/api/say', { method: 'POST', body: { text: t } });
      words.value = '';
      result.replaceChildren();
    } catch (e) {
      result.replaceChildren(el('div', { class: 'notice' }, text(e.message)));
    }
  }
  return el('div', {},
    el('h2', {}, 'Chat'),
    chatbotLine(s.chatbot),
    stream,
    waiting,
    el('form', { class: 'act', onsubmit: send }, words,
      el('p', {}, el('button', { type: 'submit' }, 'Send'))),
    result);
}

// Which model the chatbot uses, and who can read the conversation
// (FR-ENC-5): the kernel's statement, as text.
function chatbotLine(c) {
  if (!c) return el('p', { class: 'muted' }, 'This installation has no chatbot.');
  return el('p', { class: c.leaves_machine ? 'reader leaves' : 'reader' },
    'The chatbot runs on ', text(c.model), c.adapter ? [' through ', text(c.adapter)] : '', '. ', text(c.reader));
}

// One `chat.*` event of the log, drawn by its type.
function turn(e) {
  const p = e.payload || {};
  switch (e.event_type) {
    case 'chat.said':
      return el('div', { class: 'bubble owner' }, el('div', { class: 'who' }, 'You'), text(p.text, 'div'));
    case 'chat.replied':
      return el('div', { class: 'bubble bot' }, el('div', { class: 'who' }, 'The chatbot'), text(p.text, 'div'),
        (p.requests || []).length
          ? el('div', { class: 'muted' }, 'It asked the kernel for: ', text(p.requests.map((r) => r.op).join(', ')))
          : '');
    case 'chat.handled':
      return kernelCard('What the kernel did with the chatbot\'s requests', el('ul', {},
        (p.results || []).map((r) => el('li', {}, text(r.op), ': ',
          r.error !== undefined ? el('span', { class: 'refused' }, 'refused or failed: ', text(r.error))
            : r.result && r.result.goal ? ['goal ', goalLink(r.result.goal)]
              : 'done'))), e);
    case 'chat.goal_finished':
      return kernelCard('A goal the chatbot submitted has ' + (p.outcome === 'failed' ? 'failed' : 'completed'),
        el('p', {}, 'Goal ', goalLink(p.goal), p.reason ? [': ', text(p.reason)] : ''), e);
    case 'chat.refused':
      return kernelCard('The chatbot took no turn', el('p', {}, text(p.reason)), e);
    case 'chat.failed':
      return kernelCard('The chatbot could not reply', el('p', {}, text(p.reason)), e);
    default:
      return el('div', { class: 'muted' }, text(e.event_type));
  }
}

// A card from one of the kernel's events: never from a model's text.
function kernelCard(title, body, e) {
  return el('article', { class: 'card kernel' },
    el('h3', {}, 'From the kernel: ', title), body,
    el('p', { class: 'muted' }, eventLink(e.id, 'Trace')));
}

// -- start -----------------------------------------------------------------

document.getElementById('nav-overview').addEventListener('click', () => { said = null; go('overview'); });
document.getElementById('nav-chat').addEventListener('click', () => go('chat'));
document.getElementById('nav-new').addEventListener('click', () => go('new'));
document.getElementById('nav-log').addEventListener('click', () => go('log'));
document.getElementById('nav-phones').addEventListener('click', () => go('phones'));

if (!session) {
  document.getElementById('connection').replaceChildren('No session');
  document.getElementById('main').replaceChildren(el('div', { class: 'notice' },
    el('p', {}, 'This page has no session. Open the dashboard with ', el('code', {}, 'byleave dashboard'), '.')));
} else {
  readMe().then(openStream, (e) => { if (e.status !== 401) openStream(); });
}
