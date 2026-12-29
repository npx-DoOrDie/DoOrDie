// The page of a run. Everything that agents write is shown as text and never becomes markup.

const $ = (id) => document.getElementById(id);
const token = location.hash.slice(1);

const ALL = 'all';
const OVERVIEW = 'overview';
const FILES = 'files';
const VIEWS = [[ALL, 'Activity'], [OVERVIEW, 'Overview'], [FILES, 'Files']];
/** Seconds that one point of the pulse stands for. */
const BEAT = 3;

let view = ALL;
let state = null;
let events = [];
let from = 0;
let next = null;
/** Tool calls by agent and ID, to find the one that a result belongs to. */
let calls = new Map();
let unseen = 0;
let misses = 0;
let loading = false;
const drafts = new Map();

function el(tag, props = {}, ...children) {
  const { className, ...rest } = props;
  const node = document.createElement(tag);
  if (className) node.className = className;
  for (const [name, value] of Object.entries(rest)) {
    if (name.startsWith('on')) node.addEventListener(name.slice(2), value);
    else if (value === true) node.setAttribute(name, '');
    else if (value !== false && value != null) node.setAttribute(name, value);
  }
  node.append(...children.filter((child) => child != null));
  return node;
}

/** Replaces the content only if it has changed, so that focus and selection survive. */
function update(node, key, build) {
  const signature = JSON.stringify(key);
  if (node.signature === signature) return;
  node.signature = signature;
  node.replaceChildren(...build().filter((child) => child != null));
}

async function api(path, body) {
  const answer = await fetch(`/api/${path}`, {
    method: body ? 'POST' : 'GET',
    headers: { Authorization: `Bearer ${token}` },
    body: body && JSON.stringify(body),
  });
  const json = await answer.json();
  if (!answer.ok) throw Object.assign(new Error(json.error), { status: answer.status });
  return json;
}

// Text

const oneLine = (text) => text.replace(/\s+/g, ' ').trim();
const clock = (time) => new Date(time * 1000).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });
const count = (number) => Intl.NumberFormat('en', { notation: 'compact', maximumFractionDigits: 1 }).format(number);

function duration(seconds) {
  const [hours, minutes] = [Math.floor(seconds / 3600), Math.floor(seconds / 60) % 60];
  if (hours) return `${hours} h ${minutes} min`;
  return minutes ? `${minutes} min ${seconds % 60} s` : `${seconds} s`;
}

/** The few marks that models use most: code blocks, code, bold text and headings. */
function rich(text) {
  const box = el('div', { className: 'text' });
  text.split(/^```[^\n]*\n?/m).forEach((part, index) => {
    if (index % 2) return box.append(el('pre', {}, part.replace(/\n$/, '')));
    for (const piece of part.split(/(`[^`\n]+`|\*\*[^*\n]+\*\*|^#{1,6} .*$)/m)) {
      if (/^`.+`$/.test(piece)) box.append(el('code', {}, piece.slice(1, -1)));
      else if (/^\*\*.+\*\*$/.test(piece)) box.append(el('strong', {}, piece.slice(2, -2)));
      else if (/^#{1,6} /.test(piece)) box.append(el('strong', {}, piece.replace(/^#+ /, '')));
      else box.append(piece);
    }
  });
  return box;
}

/** What a tool call does, in one line. */
function describe({ tool, args }) {
  args = args ?? {};
  switch (tool) {
    case 'shell': return `$ ${args.command ?? ''}`;
    case 'edit': return `edit ${args.path ?? ''}`;
    case 'view': return `view ${args.path ?? ''}`;
    case 'skill': return `skill ${args.name ?? ''}`;
    case 'decide': return `decides: ${args.decision ?? ''}. ${args.message ?? ''}`;
    case 'agent_start': return `starts ${args.agent ?? ''}: ${args.task ?? ''}`;
    case 'agent_send': return `writes to ${args.id ?? ''}: ${args.message ?? ''}`;
    case 'agent_stop': return `stops ${args.id ?? ''}`;
    case 'agent_wait': return 'waits for messages';
    case 'agent_list': return 'lists the agents';
    default: {
      const name = tool.replace(/^mcp__/, '').replace('__', ' / ');
      return Object.keys(args).length ? `${name} ${JSON.stringify(args)}` : name;
    }
  }
}

const asText = (value) => (typeof value === 'string' ? value : JSON.stringify(value, null, 2));

function argumentsOf({ tool, args }) {
  if (tool === 'shell' && Object.keys(args ?? {}).length === 1) return [el('pre', {}, asText(args.command))];
  return Object.entries(args ?? {}).flatMap(([name, value]) => {
    const edited = tool === 'edit' && { old: 'cut', new: 'new' }[name];
    return [el('p', { className: 'label' }, name), el('pre', { className: edited || '' }, asText(value))];
  });
}

// Activity

const isAgent = () => ![ALL, OVERVIEW, FILES].includes(view);
const agentOf = (id) => state?.agents.find((agent) => agent.id === id);
const isShown = (event) =>
  event.kind !== 'result' && (view === ALL || event.who === view || (event.kind === 'message' && event.to === view));

function folded(title, build, mark) {
  const node = el('details', {}, el('summary', {}, el('code', {}, title), mark));
  node.addEventListener('toggle', () => {
    // Built on demand: a long run has thousands of these.
    if (node.open && node.children.length === 1) node.append(...build());
  });
  return node;
}

function callBody(event) {
  const { result } = event;
  const busy = !result && agentOf(event.who)?.status === 'working';
  const took = result ? result.time - event.time : 0;
  const words = [result?.failed && 'failed', busy && 'running', took > 1 && duration(took)];
  const kind = result?.failed ? 'failed' : busy ? 'busy' : '';
  const mark = el('span', { className: `state ${kind}` }, words.filter(Boolean).join(', '));
  return folded(oneLine(describe(event)).slice(0, 400), () => [
    ...argumentsOf(event),
    result && el('p', { className: 'label' }, 'Result'),
    result && el('pre', {}, result.text || '(nothing)'),
  ].filter(Boolean), mark);
}

function bodyOf(event) {
  switch (event.kind) {
    case 'call': return callBody(event);
    case 'input': return folded(`receives: ${oneLine(event.text).slice(0, 300)}`, () => [el('pre', {}, event.text)]);
    case 'message': {
      const box = rich(event.text);
      box.dataset.to = `You to ${event.to || 'the lead'}`;
      return box;
    }
    default: return rich(event.text ?? '');
  }
}

function entry(event) {
  const who = event.who
    ? el('button', { className: 'who', type: 'button', title: event.who, onclick: () => show(event.who) }, event.who)
    : el('span', { className: 'who' });
  const node = el('article', { className: `entry ${event.kind}` }, who,
    el('div', { className: 'body' }, bodyOf(event)),
    el('time', { datetime: new Date(event.time * 1000).toISOString() }, clock(event.time)));
  event.node = node;
  sift(event);
  return node;
}

function sift(event) {
  const wanted = $('filter').value.trim().toLowerCase();
  const { kind, who, tool, args, text, result } = event;
  const content = () => [kind, who, tool, asText(args ?? ''), text, result?.text].join('\n').toLowerCase();
  event.node.hidden = wanted !== '' && !content().includes(wanted);
}

/** Connects results with their calls. */
function link(added) {
  for (const event of added) {
    const key = `${event.who} ${event.id}`;
    if (event.kind === 'call') calls.set(key, event);
    else if (event.kind === 'result' && calls.has(key)) calls.get(key).result = event;
  }
}

function refreshCall(event) {
  const old = event.node;
  if (!old?.isConnected) return;
  const open = old.querySelector('details').open;
  const node = entry(event);
  old.replaceWith(node);
  if (open) node.querySelector('details').open = true;
}

const atEnd = () => $('feed').scrollHeight - $('feed').scrollTop - $('feed').clientHeight < 60;

function toEnd() {
  unseen = 0;
  $('latest').hidden = true;
  $('feed').scrollTop = $('feed').scrollHeight;
}

function append(added) {
  events.push(...added);
  link(added);
  const follow = atEnd();
  const shown = added.filter(isShown);
  $('entries').append(...shown.map(entry));
  for (const result of added.filter((event) => event.kind === 'result')) {
    const call = calls.get(`${result.who} ${result.id}`);
    if (call) refreshCall(call);
  }
  $('empty').hidden = $('entries').childElementCount > 0;
  if (follow) toEnd();
  else if (shown.length) {
    unseen += shown.length;
    $('latest').textContent = `${unseen} new ↓`;
    $('latest').hidden = false;
  }
}

function drawFeed() {
  $('entries').replaceChildren(...events.filter(isShown).map(entry));
  $('entries').classList.toggle('one', isAgent());
  $('empty').hidden = $('entries').childElementCount > 0;
  $('earlier').hidden = from === 0;
}

$('earlier').addEventListener('click', async () => {
  const feed = $('feed');
  const below = feed.scrollHeight - feed.scrollTop;
  $('earlier').disabled = true;
  try {
    const part = await api(`events?before=${from}`);
    from = part.from;
    events = [...part.events, ...events];
    calls = new Map();
    link(events);
    drawFeed();
    feed.scrollTop = feed.scrollHeight - below;
  } finally {
    $('earlier').disabled = false;
  }
});
$('latest').addEventListener('click', toEnd);
$('feed').addEventListener('scroll', () => {
  if (atEnd()) {
    unseen = 0;
    $('latest').hidden = true;
  }
});
$('filter').addEventListener('input', () => events.filter((event) => event.node?.isConnected).forEach(sift));

// Views

function show(wanted) {
  view = wanted;
  $('overview').hidden = view !== OVERVIEW;
  $('files').hidden = view !== FILES;
  $('activity').hidden = view === OVERVIEW || view === FILES;
  if (view === FILES) listFiles();
  if (!$('activity').hidden) {
    drawFeed();
    toEnd();
  }
  draw();
}

function headline() {
  const { run, outcome, live } = state;
  const ends = { done: 'Accepted', rejected: 'Rejected', unfinished: 'Stopped', failed: 'Failed' };
  if (outcome) return ends[outcome.kind];
  if (run.phase === 'done') return 'Accepted';
  if (run.phase === 'rejected') return 'Rejected';
  if (!live) return 'Not at work';
  if (run.phase === 'intake') return 'The evaluator examines the task';
  if (run.phase === 'review') return `Round ${run.round}: the evaluator checks the result`;
  return `Round ${(run.round ?? 0) + 1}: ${run.lead_id ?? 'the lead'} works`;
}

/** Agents below the one that started them. */
function tree(parent = null) {
  const natural = (a, b) => a.id.localeCompare(b.id, 'en', { numeric: true });
  const children = state.agents.filter((agent) => (agent.parent ?? null) === parent).sort(natural);
  return children.flatMap((agent) => [agent, ...tree(agent.id)]);
}

function navButton(id, content, className = '') {
  const current = String(view === id);
  return el('button', { type: 'button', className, 'aria-current': current, onclick: () => show(id) }, ...content);
}

function drawNavigation() {
  update($('views'), view, () => VIEWS.map(([id, name]) => navButton(id, [name])));
  const agents = tree();
  update($('agents'), [view, agents], () => agents.map((agent) => navButton(
    agent.id,
    [
      el('span', { className: `dot ${agent.status}`, title: agent.status }),
      el('span', {}, agent.id),
    ],
    `depth${Math.min(agent.depth, 3)}`,
  )));
}

const isLink = (url) => /^https?:\/\//.test(url ?? '');

function signIn(name) {
  return el('button', {
    type: 'button',
    onclick: async (click) => {
      click.target.disabled = true;
      // The answer comes when the sign-in is over; until then the notice shows the way.
      await api('sign_in', { server: name }).catch((error) => tell($('note'), error.message, true));
      click.target.disabled = false;
    },
  }, 'Sign in');
}

function drawNotices() {
  const { run, request, live, outcome, servers } = state;
  const ended = ['done', 'rejected'].includes(run.phase);
  const missing = live && !outcome && !request ? servers.filter((server) => server.sign_in) : [];
  const stale = misses > 2;
  update($('notices'), [request, missing, outcome, live, stale, ended], () => [
    stale && el('div', { className: 'notice' }, el('p', {},
      'No connection. The run has ended or this computer was asleep. Open the page again with: npx doordie --web')),
    !stale && request && el('div', { className: 'notice ask' }, el('p', {}, request.title),
      isLink(request.url) ? el('a', { href: request.url, target: '_blank', rel: 'noreferrer' }, 'Sign in') : null),
    ...missing.map(({ name }) => el('div', { className: 'notice' },
      el('p', {}, `Agents can't use ${name}, because nobody has signed in.`), signIn(name))),
    !stale && !live && !outcome && el('div', { className: 'notice' }, el('p', {},
      `This run is not at work. Go on with: npx doordie --resume${ended ? ' MORE INSTRUCTIONS' : ''}`)),
    outcome && el('div', { className: 'notice' }, el('p', {}, {
      done: 'The evaluator has accepted the result; it is under Overview. For more, use: npx doordie --resume YOUR WISH',
      rejected: `${outcome.text}\nAnswer with: npx doordie --resume YOUR ANSWER`,
    }[outcome.kind] ?? `${outcome.text}. Go on with: npx doordie --resume`)),
  ].filter(Boolean));
}

/** The agent that gets what is written now: a working one, or else the lead. */
function recipient() {
  const lead = state.run.lead_id ?? '';
  return isAgent() && view !== lead && agentOf(view)?.status === 'working' ? view : lead;
}

function drawActivity() {
  const working = state.live && !state.outcome;
  const agent = isAgent() ? agentOf(view) : null;
  $('title').textContent = agent ? [agent.id, agent.status].filter(Boolean).join(', ') : 'All agents';
  $('stop-agent').hidden = !(working && agent?.parent && agent.status === 'working');
  $('message').placeholder = `Message to ${recipient() || 'the lead'}`;
  $('message').setAttribute('aria-label', $('message').placeholder);
  $('composer').hidden = Boolean(state.outcome);
}

function drawPulse() {
  const now = Date.now() / 1000;
  const beats = new Array(40).fill(0);
  for (let i = events.length - 1; i >= 0; i -= 1) {
    const index = beats.length - 1 - Math.floor((now - events[i].time) / BEAT);
    if (index < 0) break;
    beats[Math.min(index, beats.length - 1)] += 1;
  }
  const step = 120 / beats.length;
  const points = beats.flatMap((beat, i) => {
    const height = Math.min(20, beat * 5);
    const x = i * step;
    // Down after every peak, as a heart does.
    return height ? [`${x},22`, `${x + step / 3},${22 - height}`, `${x + step / 1.5},24`, `${x + step},22`] : [`${x},22`];
  });
  $('pulse').firstElementChild.setAttribute('points', [...points, '120,22'].join(' '));
  $('pulse').classList.toggle('flat', !state.live || Boolean(state.outcome));
}

function drawOverview() {
  const { run, servers, outcome } = state;
  const lines = (tag, items) => el(tag, {}, ...items.map((item) => el('li', {}, rich(item))));
  const report = outcome?.kind === 'done' ? outcome.text : run.phase === 'done' && run.report;
  update($('overview'), [run, servers, outcome], () => [
    ...(report ? [el('h2', {}, 'Result'), rich(report)] : []),
    el('h2', {}, 'Task'), el('div', { className: 'text' }, run.task),
    ...(run.criteria?.length ? [el('h2', {}, 'Done when'), lines('ul', run.criteria)] : []),
    ...(run.history?.length ? [el('h2', {}, 'Decisions'), lines('ol', run.history)] : []),
    el('h2', {}, 'Setup'),
    el('dl', {}, ...(run.setup ?? []).filter(([name]) => name !== 'Task')
      .flatMap(([name, value]) => [el('dt', {}, name), el('dd', {}, value)])),
    ...(servers.length ? [
      el('h2', {}, 'MCP servers'),
      el('dl', {}, ...servers.flatMap(({ name, tools, error, sign_in: wanted }) => [
        el('dt', {}, name),
        el('dd', {}, tools ? `${tools.length} tools: ${tools.join(', ')}` : error ?? 'connecting', wanted ? ' ' : null,
          wanted && state.live && !outcome ? signIn(name) : null),
      ])),
    ] : []),
  ]);
}

function draw() {
  if (!state) return;
  const { usage, request } = state;
  const text = headline();
  if ($('headline').textContent !== text) $('headline').textContent = text;
  document.title = `${request ? '▲ Sign in' : text} · doordie`;
  const cost = usage.cost > 0 ? `$${usage.cost.toFixed(usage.cost < 1 ? 3 : 2)}` : null;
  $('usage').textContent = [duration(usage.seconds), `${count(usage.input + usage.output)} tokens`, cost]
    .filter(Boolean).join(', ');
  $('stop').hidden = !state.live || Boolean(state.outcome);
  drawNavigation();
  drawNotices();
  drawActivity();
  drawPulse();
  drawOverview();
}

// Actions

function tell(node, text, bad = false) {
  node.textContent = text;
  node.classList.toggle('bad', bad);
}

/** Asks for a second click instead of opening a dialog. */
function confirmed(button, action) {
  const name = button.textContent;
  let timer;
  const calm = () => {
    clearTimeout(timer);
    button.classList.remove('sure');
    button.textContent = name;
  };
  button.addEventListener('click', async () => {
    if (!button.classList.contains('sure')) {
      button.classList.add('sure');
      button.textContent = 'Click again to stop';
      timer = setTimeout(calm, 3000);
      return;
    }
    calm();
    button.disabled = true;
    await action().catch((error) => tell($('note'), error.message, true));
    button.disabled = false;
  });
}
confirmed($('stop'), () => api('stop', {}));
confirmed($('stop-agent'), () => api('stop_agent', { id: view }));

$('composer').addEventListener('submit', async (submit) => {
  submit.preventDefault();
  const text = $('message').value.trim();
  if (!text || !state) return;
  const to = recipient();
  try {
    const answer = await api('message', { to, text });
    $('message').value = '';
    tell($('note'), answer.note ?? `Sent. ${to || 'The lead'} reads it at the next step.`);
  } catch (error) {
    tell($('note'), error.message, true);
  }
});
$('message').addEventListener('keydown', (key) => {
  if (key.key === 'Enter' && !key.shiftKey && !key.isComposing) {
    key.preventDefault();
    $('composer').requestSubmit();
  }
});
document.addEventListener('keydown', (key) => {
  const typing = /^(INPUT|TEXTAREA|SELECT)$/.test(document.activeElement?.tagName);
  if (key.key === '/' && !typing && !$('activity').hidden) {
    key.preventDefault();
    $('filter').focus();
  }
});

// Files

async function listFiles() {
  try {
    const names = await api('files');
    const old = $('file').value;
    $('file').replaceChildren(...names.map((name) => el('option', {}, name)));
    if (names.includes(old)) $('file').value = old;
    await openFile();
  } catch (error) {
    tell($('saved'), error.message, true);
  }
}

async function openFile() {
  const name = $('file').value;
  const { text } = drafts.has(name) ? { text: drafts.get(name) } : await api(`file?name=${encodeURIComponent(name)}`);
  if ($('file').value !== name) return;
  $('editor').value = text;
  tell($('saved'), drafts.has(name) ? 'Not saved yet' : '');
}

$('file').addEventListener('change', () => openFile().catch((error) => tell($('saved'), error.message, true)));
$('editor').addEventListener('input', () => {
  drafts.set($('file').value, $('editor').value);
  tell($('saved'), 'Not saved yet');
});
$('save').addEventListener('click', async () => {
  const [name, text] = [$('file').value, $('editor').value];
  try {
    await api('file', { name, text });
    if (drafts.get(name) === text) drafts.delete(name);
    tell($('saved'), 'Saved');
  } catch (error) {
    tell($('saved'), error.message, true);
  }
});
window.addEventListener('beforeunload', (leave) => {
  if (drafts.size) leave.preventDefault();
});

// Theme

const THEMES = { auto: 'System', light: 'Light', dark: 'Dark' };

function setTheme(theme) {
  const known = theme in THEMES ? theme : 'auto';
  document.documentElement.dataset.theme = known;
  $('theme').textContent = THEMES[known];
  $('theme').title = 'Change the theme';
  localStorage.setItem('theme', known);
}
$('theme').addEventListener('click', () => {
  const names = Object.keys(THEMES);
  setTheme(names[(names.indexOf(document.documentElement.dataset.theme) + 1) % names.length]);
});
setTheme(localStorage.getItem('theme'));

// Connection

async function refresh() {
  if (loading) return;
  loading = true;
  try {
    const old = state;
    state = await api('state');
    misses = 0;
    const part = await api(next === null ? 'events' : `events?after=${next}`);
    if (next === null) from = part.from;
    next = part.next;
    append(part.events);
    $('earlier').hidden = from === 0;
    // Calls that nobody works on any more are not running.
    for (const agent of state.agents) {
      const before = old?.agents.find((other) => other.id === agent.id);
      if (before?.status === 'working' && agent.status !== 'working') {
        events.filter((event) => event.kind === 'call' && event.who === agent.id && !event.result).forEach(refreshCall);
      }
    }
    draw();
  } catch (error) {
    misses += 1;
    if (error.status === 401) {
      $('headline').textContent = error.message;
      return true;
    }
    if (state) draw();
    else if (misses > 2) $('headline').textContent = 'No connection. Open the page again with: npx doordie --web';
  } finally {
    loading = false;
  }
  return false;
}

async function poll() {
  const over = await refresh();
  // A run that has ended, or that only is a record, does not change any more.
  if (over || state?.outcome) return;
  setTimeout(poll, state?.live === false ? 5000 : 1000);
}
window.addEventListener('hashchange', () => location.reload());
show(ALL);
poll();
