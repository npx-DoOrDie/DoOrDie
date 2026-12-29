// The web client. Everything that agents write is shown as text and never becomes markup.

const $ = (id) => document.getElementById(id);
const [token, ...place] = location.hash.slice(1).split('&');

const ALL = '';
/** Seconds that one point of the pulse stands for. */
const BEAT = 3;

/** All tasks of all folders, as the server lists them. */
let hub = { runs: [], folders: [] };
/** What a new task would start with. */
let setup = null;
/** The task on the screen, or null for a new one. */
let run = null;
let view = 'activity';
/** The agent whose activity is shown. */
let agent = ALL;
let unseen = 0;
let misses = 0;
let busy = false;
/** Files that are not saved, and texts that are not sent. */
const files = new Map();
const texts = new Map();

const chosen = {
  get folder() { return localStorage.getItem('folder') ?? ''; },
  set folder(path) { localStorage.setItem('folder', path); },
  get docker() { return localStorage.getItem('docker') !== 'no'; },
  set docker(on) { localStorage.setItem('docker', on ? 'yes' : 'no'); },
};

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

function icon(name, className = '') {
  const space = 'http://www.w3.org/2000/svg';
  const [svg, use] = [document.createElementNS(space, 'svg'), document.createElementNS(space, 'use')];
  use.setAttribute('href', `#i-${name}`);
  svg.setAttribute('class', className);
  svg.setAttribute('aria-hidden', 'true');
  svg.append(use);
  return svg;
}
for (const button of document.querySelectorAll('[data-icon]')) button.prepend(icon(button.dataset.icon));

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

/** Asks about one task. */
function ask(path, body, { folder, id } = run) {
  return api(`${path}${path.includes('?') ? '&' : '?'}${new URLSearchParams({ folder, id })}`, body);
}

function tell(node, text, bad = false) {
  node.textContent = text;
  node.classList.toggle('bad', bad);
}
const complain = (error) => tell($('note'), error.message, true);

// Text

const oneLine = (text) => text.replace(/\s+/g, ' ').trim();
const clock = (time) => new Date(time * 1000).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' });
const base = (path) => path.split(/[\\/]/).filter(Boolean).pop() ?? path;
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

/** The picture for a tool call. */
function pictureOf({ kind, tool }) {
  if (kind !== 'call') return { message: 'message', input: 'message', warn: 'alert', status: 'activity' }[kind] ?? 'agent';
  if (tool.startsWith('agent_')) return 'agent';
  return { shell: 'shell', edit: 'edit', view: 'view', skill: 'skill', decide: 'check' }[tool] ?? 'plug';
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

const agentOf = (id) => run.state?.agents.find((other) => other.id === id);
const isShown = (event) =>
  event.kind !== 'result' && (agent === ALL || event.who === agent || (event.kind === 'message' && event.to === agent));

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
    ? el('button', { className: 'who', type: 'button', title: event.who, onclick: () => choose(event.who) }, event.who)
    : el('span', { className: 'who' });
  const node = el('article', { className: `entry ${event.kind}` }, who, icon(pictureOf(event)),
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
    if (event.kind === 'call') run.calls.set(key, event);
    else if (event.kind === 'result' && run.calls.has(key)) run.calls.get(key).result = event;
  }
}

function refreshCall(event) {
  const old = event.node;
  if (!old?.isConnected) return;
  const { open } = old.querySelector('details');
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
  if (!added.length) return;
  run.events.push(...added);
  link(added);
  const follow = atEnd();
  const shown = added.filter(isShown);
  $('entries').append(...shown.map(entry));
  for (const result of added.filter((event) => event.kind === 'result')) {
    const call = run.calls.get(`${result.who} ${result.id}`);
    if (call) refreshCall(call);
  }
  $('empty').hidden = $('entries').childElementCount > 0;
  if (follow) toEnd();
  else if (shown.length) {
    unseen += shown.length;
    $('latest').lastElementChild.textContent = `${unseen} new`;
    $('latest').hidden = false;
  }
}

function drawFeed() {
  $('entries').replaceChildren(...run.events.filter(isShown).map(entry));
  $('entries').classList.toggle('one', agent !== ALL);
  $('empty').hidden = $('entries').childElementCount > 0;
  $('earlier').hidden = run.from === 0;
}

$('earlier').addEventListener('click', async () => {
  const [feed, asked] = [$('feed'), run];
  const below = feed.scrollHeight - feed.scrollTop;
  $('earlier').disabled = true;
  try {
    const part = await ask(`events?before=${run.from}`);
    if (run !== asked) return;
    run.from = part.from;
    run.events = [...part.events, ...run.events];
    run.calls = new Map();
    link(run.events);
    drawFeed();
    feed.scrollTop = feed.scrollHeight - below;
  } catch (error) {
    complain(error);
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
$('filter').addEventListener('input', () => run?.events.filter((event) => event.node?.isConnected).forEach(sift));

// Views

/** Shows one agent, or all. */
function choose(id) {
  agent = id;
  show('activity');
}

function show(wanted) {
  view = wanted;
  for (const name of ['activity', 'overview', 'files']) $(name).hidden = name !== view;
  for (const tab of document.querySelectorAll('[data-view]')) {
    tab.setAttribute('aria-pressed', String(tab.dataset.view === view));
  }
  $('find').hidden = view !== 'activity';
  if (!run) return;
  if (view === 'files') listFiles();
  if (view === 'activity') {
    drawFeed();
    toEnd();
  }
  draw();
}
for (const tab of document.querySelectorAll('[data-view]')) tab.addEventListener('click', () => show(tab.dataset.view));

/** How a task is doing: picture, color and words. */
function condition({ live, asks, phase, outcome }) {
  if (live) return asks ? ['key', 'ask', 'Needs you'] : ['activity', 'work', 'At work'];
  if (phase === 'done') return ['check', 'done', 'Accepted'];
  if (phase === 'rejected') return ['message', 'ask', 'Needs an answer'];
  return outcome === 'failed' ? ['alert', 'bad', 'Failed'] : ['pause', '', 'Stopped'];
}

function headline() {
  const { live, request, outcome, run: { phase, round, lead_id: lead } } = run.state;
  if (!live) return condition({ phase, outcome: outcome?.kind })[2];
  if (request) return 'Waits for you to sign in';
  if (phase === 'intake') return 'The evaluator examines the task';
  if (phase === 'review') return `Round ${round}: the evaluator checks the result`;
  return `Round ${(round ?? 0) + 1}: ${lead ?? 'the lead'} works`;
}

/** Agents below the one that started them. */
function tree(parent = null) {
  const natural = (a, b) => a.id.localeCompare(b.id, 'en', { numeric: true });
  const children = run.state.agents.filter((other) => (other.parent ?? null) === parent).sort(natural);
  return children.flatMap((other) => [other, ...tree(other.id)]);
}

function drawAgents() {
  const agents = tree();
  update($('agents'), [agent, agents], () => [{ id: ALL }, ...agents].map(({ id, status }) => el(
    'button',
    { type: 'button', 'aria-pressed': String(agent === id), onclick: () => choose(id) },
    status ? el('span', { className: `dot ${status}`, title: status }) : null,
    id || 'All agents',
  )));
}

/** Tasks by folder; the folder with the latest change comes first. */
function drawRuns() {
  const folders = new Map();
  for (const item of [...hub.runs].sort((a, b) => b.changed - a.changed)) {
    folders.set(item.folder, [...(folders.get(item.folder) ?? []), item]);
  }
  // The order inside a folder does not change while tasks work.
  for (const items of folders.values()) items.sort((a, b) => b.id - a.id);
  const key = hub.runs.map(({ changed, ...rest }) => rest);
  update($('runs'), [run?.folder, run?.id, [...folders.keys()], key], () => {
    if (!folders.size) return [el('p', { className: 'hint' }, 'Your tasks appear here. Several can work at the same time.')];
    return [...folders].flatMap(([folder, items]) => [
      el('h3', { title: folder }, icon('folder'), el('span', {}, base(folder))),
      ...items.map((item) => {
        const [picture, color, words] = condition(item);
        const current = String(run?.folder === folder && run?.id === item.id);
        const go = () => open(folder, item.id);
        const mark = icon(picture, `mark ${color}`);
        return el('button', { type: 'button', className: 'run', 'aria-current': current, title: `${words}: ${item.task}`, onclick: go },
          mark, el('span', {}, item.task), el('small', {}, String(item.id)));
      }),
    ]);
  });
}

const isLink = (url) => /^https?:\/\//.test(url ?? '');

function signIn(name) {
  return el('button', {
    type: 'button',
    onclick: async (click) => {
      const button = click.currentTarget;
      button.disabled = true;
      // The answer comes when the sign-in is over; until then the notice shows the way.
      await ask('sign_in', { server: name }).catch(complain);
      button.disabled = false;
    },
  }, icon('key'), 'Sign in');
}

function notice(picture, text, action, className = '') {
  return el('div', { className: `notice ${className}` }, icon(picture), el('p', {}, text), action);
}

function drawNotices() {
  const { request, live, servers } = run?.state ?? {};
  const missing = live && !request ? servers.filter((server) => server.sign_in) : [];
  const lost = misses > 2;
  const needs = !live && setup ? [
    chosen.docker && setup.docker,
    setup.settings.OPENAI_API_KEY || setup.settings.OPENAI_BASE_URL ? null : 'key',
  ] : [];
  update($('notices'), [request, missing, lost, needs], () => [
    lost && notice('alert', 'No connection. Open doordie again, or run: npx doordie'),
    request && notice('key', request.title, isLink(request.url)
      ? el('a', { href: request.url, target: '_blank', rel: 'noreferrer' }, icon('out'), 'Sign in') : null, 'ask'),
    ...missing.map(({ name }) => notice('key', `Agents can't use ${name}, because nobody has signed in.`, signIn(name))),
    needs[1] && notice('key', 'Add the key of your provider, so that agents can think.',
      el('button', { type: 'button', onclick: openSettings }, 'Add a key')),
    needs[0] && notice('shield', `${needs[0]}. It keeps agents inside the folder. Start it, or switch the sandbox off.`,
      el('button', { type: 'button', onclick: loadSetup }, 'Check again')),
  ].filter(Boolean));
}

function drawPulse() {
  const now = Date.now() / 1000;
  const beats = new Array(40).fill(0);
  for (let i = run.events.length - 1; i >= 0; i -= 1) {
    const index = beats.length - 1 - Math.floor((now - run.events[i].time) / BEAT);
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
  $('pulse').classList.toggle('flat', !run.state.live);
}

function drawOverview() {
  const { run: task, servers, outcome, live } = run.state;
  const lines = (tag, items) => el(tag, {}, ...items.map((item) => el('li', {}, rich(item))));
  const report = outcome?.kind === 'done' ? outcome.text : task.phase === 'done' && task.report;
  update($('overview'), [task, servers, outcome], () => [
    ...(report ? [el('h2', {}, 'Result'), rich(report)] : []),
    el('h2', {}, 'Task'), el('div', { className: 'text' }, task.task),
    ...(task.criteria?.length ? [el('h2', {}, 'Done when'), lines('ul', task.criteria)] : []),
    ...(task.history?.length ? [el('h2', {}, 'Decisions'), lines('ol', task.history)] : []),
    el('h2', {}, 'Setup'),
    el('dl', {}, ...(task.setup ?? []).filter(([name]) => name !== 'Task')
      .flatMap(([name, value]) => [el('dt', {}, name), el('dd', {}, value)])),
    ...(servers.length ? [
      el('h2', {}, 'MCP servers'),
      el('dl', {}, ...servers.flatMap(({ name, tools, error, sign_in: wanted }) => [
        el('dt', {}, name),
        el('dd', {}, tools ? `${tools.length} tools: ${tools.join(', ')}` : error ?? 'connecting', wanted ? ' ' : null,
          wanted && live ? signIn(name) : null),
      ])),
    ] : []),
  ]);
}

/** What was left behind, right above the place for the answer. */
function drawOutcome() {
  const { live, outcome, run: { phase } } = run.state;
  // The overview has the result already, and the editor needs the space.
  const hidden = live || !outcome?.text || view === 'files' || (view === 'overview' && phase === 'done');
  update($('outcome'), [hidden, outcome, phase], () => {
    if (hidden) return [];
    const [picture, color] = condition({ phase, outcome: outcome.kind });
    return [icon(picture, `mark ${color}`), rich(outcome.text)];
  });
}

/** The agent that gets what is written now: a working one, or else the lead. */
function recipient() {
  const lead = run.state.run.lead_id ?? '';
  return agent !== ALL && agent !== lead && agentOf(agent)?.status === 'working' ? agent : lead;
}

function drawComposer() {
  const live = Boolean(run?.state?.live);
  const phase = run?.state?.run.phase;
  const options = run?.state?.options;
  $('main').classList.toggle('home', !run);
  $('main').classList.toggle('live', live);
  const [placeholder, picture, label] = !run ? ['Describe the result you want, or paste a link to a task', 'send', 'Start']
    : live ? [`Message to ${recipient() || 'the lead'}`, 'send', 'Send']
      : [{ rejected: 'Your answer', done: 'What else should be done?' }[phase] ?? 'Add instructions, or just resume', 'play', 'Resume'];
  $('message').placeholder = placeholder;
  $('message').setAttribute('aria-label', placeholder);
  update($('send'), [picture, label, busy], () => [icon(picture), busy ? 'Starting' : label]);
  $('send').disabled = busy;
  $('send').classList.toggle('busy', busy);
  const picked = run && live && agent !== ALL ? agentOf(agent) : null;
  $('stop-agent').hidden = !(picked?.parent && picked.status === 'working');

  $('folder').lastElementChild.textContent = base(setup?.folder ?? chosen.folder);
  $('folder').title = setup?.folder ?? '';
  $('sandbox').className = `chip ${chosen.docker ? '' : 'open'}`;
  $('sandbox').title = chosen.docker
    ? 'Agents work in Docker and reach only the folder'
    : 'Agents work directly on this computer, with all your rights';
  $('sandbox').setAttribute('aria-pressed', String(chosen.docker));
  update($('sandbox'), chosen.docker, () => [icon(chosen.docker ? 'shield' : 'open-shield'), chosen.docker ? 'Docker' : 'No sandbox']);
  $('model').placeholder = options?.model ?? setup?.model ?? 'Model';
  const limit = options?.limits?.cost_usd;
  $('budget').placeholder = limit ? `$${limit}` : 'No limit, $';
}

function draw() {
  drawRuns();
  drawNotices();
  drawComposer();
  const working = hub.runs.filter((item) => item.live).length;
  $('stop-all').hidden = !working;
  const asks = hub.runs.some((item) => item.asks);
  document.title = asks ? 'Sign in · doordie' : working ? `${working} at work · doordie` : 'doordie';
  if (!run?.state) return;
  const { usage, live, request, outcome, run: { phase } } = run.state;
  const [picture, color] = condition({ live, asks: request, phase, outcome: outcome?.kind });
  update($('badge'), [picture, color], () => [icon(picture, `mark ${color}`)]);
  const text = headline();
  if ($('headline').textContent !== text) $('headline').textContent = text;
  const cost = usage.cost > 0 ? `$${usage.cost.toFixed(usage.cost < 1 ? 3 : 2)}` : null;
  $('usage').textContent = [
    duration(usage.seconds ?? 0), `${count((usage.input ?? 0) + (usage.output ?? 0))} tokens`, cost,
  ].filter(Boolean).join(', ');
  $('stop').hidden = !live;
  $('delete').hidden = live;
  const follow = atEnd();
  drawAgents();
  drawPulse();
  drawOverview();
  drawOutcome();
  // What appears below makes the feed smaller.
  if (follow) toEnd();
}

// Going from task to task

const keyOf = () => (run ? `${run.folder} ${run.id}` : '');

/** Shows a task, or the place for a new one. */
function go(next) {
  texts.set(keyOf(), $('message').value);
  run = next && { ...next, state: null, events: [], calls: new Map(), from: 0, next: null };
  agent = ALL;
  document.body.classList.remove('listed');
  for (const id of ['headline', 'usage']) $(id).textContent = '';
  for (const id of ['badge', 'agents', 'overview', 'outcome']) update($(id), null, () => []);
  $('message').value = texts.get(keyOf()) ?? '';
  $('model').value = '';
  $('budget').value = '';
  $('filter').value = '';
  $('stop').hidden = true;
  $('delete').hidden = true;
  tell($('note'), '');
  if (run) {
    show('activity');
    refresh();
  } else {
    draw();
  }
  loadSetup();
  $('message').focus();
}

/** The address holds the task, so that going back and reloading work. */
function route(address) {
  const wanted = new URLSearchParams(address);
  const [folder, id] = [wanted.get('folder'), Number(wanted.get('id'))];
  if (folder && !id) chosen.folder = folder;
  if (folder && id && run?.folder === folder && run.id === id) return;
  go(folder && id ? { folder, id } : null);
}

function open(folder, id) {
  location.hash = `${token}&${new URLSearchParams({ folder, id })}`;
}

window.addEventListener('hashchange', () => {
  const [other, ...rest] = location.hash.slice(1).split('&');
  if (other === token) route(rest.join('&'));
  else location.reload();
});
$('new').addEventListener('click', () => {
  if (run) location.hash = token;
  else $('message').focus();
  document.body.classList.remove('listed');
});
$('menu').addEventListener('click', () => document.body.classList.toggle('listed'));
$('shade').addEventListener('click', () => document.body.classList.remove('listed'));

// Actions

/** Asks for a second click instead of opening a dialog. */
function confirmed(button, action) {
  const label = button.lastChild;
  const name = label.textContent;
  let timer;
  const calm = () => {
    clearTimeout(timer);
    button.classList.remove('sure');
    label.textContent = name;
  };
  button.addEventListener('click', async () => {
    if (!button.classList.contains('sure')) {
      button.classList.add('sure');
      label.textContent = 'Click again';
      timer = setTimeout(calm, 3000);
      return;
    }
    calm();
    button.disabled = true;
    await action().catch(complain);
    button.disabled = false;
  });
}
confirmed($('stop'), async () => {
  await ask('stop', {});
  tell($('note'), 'The run stops. You can resume it at any time.');
});
confirmed($('stop-all'), async () => {
  await api('stop_all', {});
  await refreshHub();
});
confirmed($('stop-agent'), () => ask('stop_agent', { id: agent }));
confirmed($('delete'), async () => {
  await ask('delete', {});
  location.hash = token;
  await refreshHub();
});

/** Starts a new task, or lets one go on. */
async function launch(text) {
  const from = run;
  const body = { task: text, model: $('model').value, max_cost: $('budget').value.replace(/^\$/, ''), docker: chosen.docker };
  busy = true;
  draw();
  tell($('note'), body.docker ? 'Checks the model and starts Docker. The first time, this downloads the image.' : 'Checks the model.');
  try {
    const { folder, id } = from ? await ask('resume', body) : await api('start', { ...body, folder: chosen.folder });
    texts.delete(from ? `${from.folder} ${from.id}` : '');
    if (run === from) {
      $('message').value = '';
      $('model').value = '';
      $('budget').value = '';
      tell($('note'), '');
    }
    await refreshHub();
    if (!from && !run) open(folder, id);
  } catch (error) {
    if (run === from) complain(error);
  } finally {
    busy = false;
    draw();
  }
}

$('composer').addEventListener('submit', async (submit) => {
  submit.preventDefault();
  const text = $('message').value.trim();
  if (busy || (run && !run.state)) return;
  if (!run?.state.live) {
    const ended = !run || ['done', 'rejected'].includes(run.state.run.phase);
    if (text || !ended) await launch(text);
    else $('message').focus();
    return;
  }
  if (!text) return;
  const to = recipient();
  try {
    await ask('message', { to, text });
    $('message').value = '';
    tell($('note'), `Sent. ${to || 'The lead'} reads it at the next step.`);
  } catch (error) {
    complain(error);
  }
});
$('message').addEventListener('keydown', (key) => {
  if (key.key === 'Enter' && !key.shiftKey && !key.isComposing) {
    key.preventDefault();
    $('composer').requestSubmit();
  }
});
$('sandbox').addEventListener('click', () => {
  chosen.docker = !chosen.docker;
  tell($('note'), chosen.docker ? '' : 'Without the sandbox, agents can read, change and delete everything that you can.', !chosen.docker);
  draw();
});
document.addEventListener('keydown', (key) => {
  const typing = /^(INPUT|TEXTAREA|SELECT)$/.test(document.activeElement?.tagName);
  if (key.key === '/' && !typing && run && view === 'activity') {
    key.preventDefault();
    $('filter').focus();
  }
});

// Settings

async function loadSetup() {
  const folder = run?.folder ?? chosen.folder;
  try {
    const found = await api(`setup?${new URLSearchParams({ folder })}`);
    if (folder !== (run?.folder ?? chosen.folder)) return;
    setup = found;
  } catch (error) {
    // The folder may be gone; the default one always works.
    if (!run && chosen.folder && error.status === 400) {
      chosen.folder = '';
      await loadSetup();
      return;
    }
    complain(error);
  }
  draw();
}

const FIELDS = { OPENAI_API_KEY: 'set-key', OPENAI_BASE_URL: 'set-url', OPENAI_MODEL: 'set-model' };

async function openSettings() {
  await loadSetup();
  if (!setup) return;
  const about = { environment: 'Set by the environment', folder: 'Set by .env in the folder' };
  for (const [name, id] of Object.entries(FIELDS)) {
    const { value = '', from } = setup.settings[name] ?? {};
    $(id).value = value;
    $(id).disabled = from in about;
    $(id).placeholder = about[from]
      ?? { 'set-key': from ? 'Saved. Type to replace it' : 'sk-…', 'set-url': setup.url, 'set-model': setup.model ?? '' }[id];
  }
  $('get-key').href = setup.keys;
  tell($('settings').querySelector('.problem'), '');
  $('settings').showModal();
}
$('open-settings').addEventListener('click', openSettings);
$('save-settings').addEventListener('click', async () => {
  const fields = Object.entries(FIELDS).filter(([, id]) => !$(id).disabled);
  const values = fields.map(([name, id]) => [name, $(id).value.trim()]);
  // The saved key is not shown, so an empty field means that it stays.
  const changed = Object.fromEntries(values.filter(([name, value]) => name !== 'OPENAI_API_KEY' || value));
  try {
    await api('setup', changed);
    $('settings').close();
    await loadSetup();
  } catch (error) {
    tell($('settings').querySelector('.problem'), error.message);
  }
});

// Folders

async function browse(path, body) {
  const problem = $('picker').querySelector('.problem');
  try {
    const found = await (body ? api('folders', body) : api(`folders?${new URLSearchParams({ path })}`));
    const separator = found.path.includes('\\') ? '\\' : '/';
    const inside = (name) => found.path.replace(/[\\/]$/, '') + separator + name;
    $('path').value = found.path;
    $('parent').disabled = !found.parent;
    $('parent').onclick = () => browse(found.parent);
    $('folders').replaceChildren(...found.folders.map((name) =>
      el('button', { type: 'button', onclick: () => browse(inside(name)) }, icon('folder'), name)));
    if (!found.folders.length) $('folders').append(el('p', { className: 'hint' }, 'No folders in here.'));
    $('folders').scrollTop = 0;
    tell(problem, '');
    return true;
  } catch (error) {
    tell(problem, error.message);
    return false;
  }
}

$('folder').addEventListener('click', async () => {
  $('picker').showModal();
  // The default folder does not exist before its first task.
  if (!await browse(chosen.folder)) await browse('');
});
$('path').addEventListener('keydown', (key) => {
  if (key.key !== 'Enter') return;
  key.preventDefault();
  browse($('path').value);
});
async function createFolder() {
  const name = $('new-folder').value.trim();
  if (name && await browse(null, { path: $('path').value, name })) $('new-folder').value = '';
}
$('create').addEventListener('click', createFolder);
$('new-folder').addEventListener('keydown', (key) => {
  if (key.key !== 'Enter') return;
  key.preventDefault();
  createFolder();
});
$('choose').addEventListener('click', async () => {
  if (!await browse($('path').value)) return;
  chosen.folder = $('path').value;
  $('picker').close();
  await loadSetup();
});

// Files

const draftOf = (name) => `${run.folder} ${name}`;

async function listFiles() {
  try {
    const names = await ask('files');
    const old = $('file').value;
    $('file').replaceChildren(...names.map((name) => el('option', {}, name)));
    if (names.includes(old)) $('file').value = old;
    await openFile();
  } catch (error) {
    tell($('saved'), error.message, true);
  }
}

async function openFile() {
  const [name, asked] = [$('file').value, run];
  const draft = files.get(draftOf(name));
  const text = draft ?? (await ask(`file?name=${encodeURIComponent(name)}`)).text;
  if ($('file').value !== name || run !== asked) return;
  $('editor').value = text;
  tell($('saved'), draft === undefined ? '' : 'Not saved yet');
}

$('file').addEventListener('change', () => openFile().catch((error) => tell($('saved'), error.message, true)));
$('editor').addEventListener('input', () => {
  files.set(draftOf($('file').value), $('editor').value);
  tell($('saved'), 'Not saved yet');
});
$('save').addEventListener('click', async () => {
  const [name, text] = [$('file').value, $('editor').value];
  const draft = draftOf(name);
  try {
    await ask('file', { name, text });
    if (files.get(draft) === text) files.delete(draft);
    tell($('saved'), 'Saved');
  } catch (error) {
    tell($('saved'), error.message, true);
  }
});
window.addEventListener('beforeunload', (leave) => {
  if (files.size) leave.preventDefault();
});

// Theme

const THEMES = { auto: 'System', light: 'Light', dark: 'Dark' };

function setTheme(theme) {
  const known = theme in THEMES ? theme : 'auto';
  document.documentElement.dataset.theme = known;
  $('theme').replaceChildren(icon(known));
  $('theme').title = `Theme: ${THEMES[known]}`;
  $('theme').setAttribute('aria-label', $('theme').title);
  localStorage.setItem('theme', known);
}
$('theme').addEventListener('click', () => {
  const names = Object.keys(THEMES);
  setTheme(names[(names.indexOf(document.documentElement.dataset.theme) + 1) % names.length]);
});
setTheme(localStorage.getItem('theme'));

// Connection

/** Whether the server refuses this page, so that asking again is useless. */
let refused = false;

function failed(error) {
  if (error.status === 401) {
    refused = true;
    complain(error);
  }
  // An answer with an error is no lost connection.
  if (error.status === undefined) misses += 1;
}

async function refreshHub() {
  try {
    hub = await api('hub');
    misses = 0;
  } catch (error) {
    failed(error);
  }
  draw();
}

async function refresh() {
  const asked = run;
  if (!asked || asked.loading) return;
  asked.loading = true;
  try {
    const state = await ask('state', undefined, asked);
    const part = await ask(asked.next === null ? 'events' : `events?after=${asked.next}`, undefined, asked);
    if (run !== asked) return;
    const old = run.state;
    run.state = state;
    if (run.next === null) run.from = part.from;
    run.next = part.next;
    append(part.events);
    $('earlier').hidden = run.from === 0;
    // Calls that nobody works on any more are not running.
    for (const { id, status } of state.agents) {
      const before = old?.agents.find((other) => other.id === id);
      if (before?.status === 'working' && status !== 'working') {
        run.events.filter((event) => event.kind === 'call' && event.who === id && !event.result).forEach(refreshCall);
      }
    }
    draw();
  } catch (error) {
    if (run !== asked) return;
    failed(error);
    if (!run.state && error.status) tell($('note'), error.message, true);
  } finally {
    asked.loading = false;
  }
}

function every(seconds, action) {
  const next = async () => {
    await action();
    if (!refused) setTimeout(next, seconds() * 1000);
  };
  next();
}

show('activity');
route(place.join('&'));
every(() => (document.hidden ? 10 : 3), refreshHub);
every(() => (run?.state?.live ? 1 : 3), refresh);
