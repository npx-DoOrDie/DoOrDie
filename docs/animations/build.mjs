// Writes the animated SVG files in docs/public: `npm run animations`.
//
// They work as plain images, on GitHub too: no scripts, no fonts to load. Each exists for light
// and dark pages. Readers who prefer reduced motion see one telling frame.

import { writeFileSync } from 'node:fs'
import { goal, pulse, rounds, task, teams, toPath, verdicts } from './story.mjs'

const themes = {
  light: { paper: '#fff9f8', line: '#f7dedb', strong: '#efc4bf', ink: '#1d2433', soft: '#5c6475', die: '#c92f45', live: '#0b7a5e', chip: '#ffffff' },
  dark: { paper: '#111827', line: '#1b2538', strong: '#28354d', ink: '#eef1f7', soft: '#a3adbf', die: '#ff7d72', live: '#5fe0b1', chip: '#1a2436' },
}
const MONO = 'ui-monospace, SFMono-Regular, Menlo, Consolas, monospace'
const SANS = '-apple-system, BlinkMacSystemFont, Segoe UI, Helvetica, Arial, sans-serif'

const escape = (s) => s.replace(/&/g, '&amp;').replace(/</g, '&lt;')

/** Collects keyframes on one shared clock, so that everything stays in step. */
function clock(total, still) {
  const css = []
  const at = (t) => `${((Math.min(t, total) / total) * 100).toFixed(3)}%`
  const add = (frames) => {
    const name = `a${css.length}`
    css.push(`@keyframes ${name}{${frames}}.${name}{animation-name:${name}}`)
    return `m ${name}`
  }
  return {
    /** Visible from `from` to `to`. */
    show(from, to = total, fade = 0.25) {
      const start = from <= 0 ? '0%{opacity:1}' : `0%,${at(from)}{opacity:0}${at(from + fade)}{opacity:1}`
      const end = to >= total ? '100%{opacity:1}' : `${at(to)}{opacity:1}${at(to + fade)},100%{opacity:0}`
      return add(start + end)
    },
    /** `steps` are [time, css] pairs. */
    frames(steps) {
      const first = steps[0]
      const last = steps[steps.length - 1]
      return add(`0%{${first[1]}}${steps.map(([t, value]) => `${at(t)}{${value}}`).join('')}100%{${last[1]}}`)
    },
    style: () =>
      `.m{animation-duration:${total}s;animation-timing-function:linear;animation-iteration-count:infinite}` +
      css.join('') +
      `@media (prefers-reduced-motion:reduce){.m{animation-play-state:paused;animation-delay:-${still}s}}`,
  }
}

const grid = (c, x, y, w, h) => `
<defs><pattern id="g" x="${x}" y="${y}" width="40" height="40" patternUnits="userSpaceOnUse">
<path d="M8 0V40M16 0V40M24 0V40M32 0V40M0 8H40M0 16H40M0 24H40M0 32H40" stroke="${c.line}"/>
<path d="M0 0V40M0 0H40" stroke="${c.strong}"/></pattern></defs>
<rect x="${x}" y="${y}" width="${w}" height="${h}" fill="url(#g)"/>`

const page = (c, w, h, title, style, body) => `<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 ${w} ${h}" width="${w}" height="${h}" role="img" aria-label="${escape(title)}">
<title>${escape(title)}</title>
<style>text{font-family:${SANS};fill:${c.ink}}.mono{font-family:${MONO}}.soft{fill:${c.soft}}.die{fill:${c.die}}.live{fill:${c.live}}.b{font-weight:700}${style}</style>
<rect width="${w}" height="${h}" rx="14" fill="${c.paper}"/>
${body}
</svg>
`

function story(c) {
  const [W, H] = [880, 500]
  const typing = 2.4
  const length = 3.4
  const end = typing + rounds.length * length
  const k = clock(end + 6, end + 3)
  const start = (i) => typing + i * length
  const judged = (i) => start(i) + length * 0.8
  let out = grid(c, 0, 72, W, 240)

  // The command appears word by word.
  let x = 28
  const words = ['$', 'npx', 'doordie', ...task.split(' ')]
  words.forEach((word, i) => {
    const kind = i === 0 ? 'soft' : i < 3 ? 'b' : ''
    const t = i === 0 ? 0 : 0.3 + i * 0.15
    out += `<g class="${k.show(t, undefined, 0.05)}"><text x="${x}" y="45" font-size="21" class="mono ${kind}" textLength="${word.length * 12.6}">${word}</text></g>`
    x += (word.length + 1) * 12.6
  })

  // The pulse.
  const parts = pulse(W, 266, 132)
  const step = W / rounds.length
  parts.forEach((points, i) => {
    let sum = 0
    const lengths = points.map((p, j) => (sum += j ? Math.hypot(p[0] - points[j - 1][0], p[1] - points[j - 1][1]) : 0))
    const time = (p) => start(i) + ((p[0] - i * step) / step) * length * 0.8
    const frames = [[start(i), `stroke-dashoffset:${sum.toFixed(1)}`]]
    points.forEach((p, j) => j && frames.push([time(p), `stroke-dashoffset:${(sum - lengths[j]).toFixed(1)}`]))
    const color = rounds[i].balance ? c.live : c.die
    out += `<g class="${k.show(start(i), undefined, 0.01)}"><path class="${k.frames(frames)}" d="${toPath(points)}" fill="none" stroke="${color}" stroke-width="${i === 5 ? 7 : 4}" stroke-linejoin="round" stroke-linecap="round" stroke-dasharray="${sum.toFixed(1)}"/></g>`
  })

  rounds.forEach((round, i) => {
    const left = i * step
    out += `<g class="${k.show(start(i))}"><text x="${left + 14}" y="99" font-size="17" class="soft">Round ${i + 1}</text></g>`
    const kind = { continue: '', replan: 'die', accept: 'live' }[round.verdict]
    out += `<g class="${k.show(judged(i))}"><text x="${left + 14}" y="122" font-size="19" class="b ${kind}">${verdicts[round.verdict]}</text></g>`
  })

  // The teams under their rounds. A replaced team fades.
  teams.forEach((team, i) => {
    const mine = rounds.map((r, j) => (r.team === i ? j : -1)).filter((j) => j >= 0)
    const [from, to] = [mine[0], mine[mine.length - 1]]
    const left = from * step + 6
    const width = (to - from + 1) * step - 12
    const gone = i < teams.length - 1 ? judged(to) + 0.3 : 0
    const dim = i < teams.length - 1 ? k.frames([[gone, 'opacity:1'], [gone + 0.3, 'opacity:.45']]) : ''
    out += `<g class="${k.show(start(from))}"><g class="${dim}"><rect x="${left}" y="324" width="${width}" height="46" rx="8" fill="${c.chip}" stroke="${c.strong}" stroke-width="1.5"/>
<text x="${left + 14}" y="353" font-size="18" class="b">${team.name}</text></g></g>`
  })

  // What the evaluator says, and the balance.
  out += `<text x="28" y="412" font-size="17" class="soft">Evaluator</text><text x="600" y="412" font-size="17" class="soft">Wallet</text>`
  out += `<g class="${k.show(0, judged(0))}"><text x="28" y="446" font-size="23">Done when the wallet holds 20 USDC.</text></g>`
  out += `<g class="${k.show(0, judged(0))}"><text x="600" y="446" font-size="26" class="b">0.00 USDC</text></g>`
  rounds.forEach((round, i) => {
    const until = i + 1 < rounds.length ? judged(i + 1) : undefined
    const cls = k.show(judged(i) + 0.25, until)
    out += `<g class="${cls}"><text x="28" y="446" font-size="23" class="${i === 5 ? 'live b' : ''}">${round.short}</text>
<text x="600" y="446" font-size="26" class="b ${i === 5 ? 'live' : ''}">${round.balance.toFixed(2)} USDC</text></g>`
  })
  const bar = [[typing, 'transform:scaleX(0)']]
  rounds.forEach((round, i) => {
    const before = i ? rounds[i - 1].balance : 0
    bar.push([judged(i), `transform:scaleX(${Math.min(before / goal, 1)})`], [judged(i) + 0.5, `transform:scaleX(${Math.min(round.balance / goal, 1)})`])
  })
  out += `<rect x="600" y="462" width="252" height="10" rx="5" fill="${c.strong}"/><g transform="translate(600 462)"><rect class="${k.frames(bar)}" width="252" height="10" rx="5" fill="${c.live}"/></g>`
  out += `<text x="28" y="475" font-size="16" class="soft">Simulated run</text>`
  return page(c, W, H, 'Simulated run: six rounds and three teams of agents until the wallet holds 20 USDC', k.style(), out)
}

function loop(c) {
  const [W, H] = [880, 420]
  const k = clock(20, 18.5)
  const [cx, cy, rx, ry] = [440, 205, 250, 118]
  const point = (a) => [cx + rx * Math.cos(a), cy + ry * Math.sin(a)]
  let out = grid(c, 0, 0, W, H).replace('<rect ', '<rect opacity=".5" rx="14" ')
  out += `<ellipse cx="${cx}" cy="${cy}" rx="${rx}" ry="${ry}" fill="none" stroke="${c.soft}" stroke-width="2.5" stroke-dasharray="2 9" stroke-linecap="round"/>`

  // A message travels to the team over the top and comes back below.
  const laps = [2, 7.5, 13]
  const move = [[1, 'transform:translate(-20px,205px)'], [2, `transform:translate(${cx - rx}px,${cy}px)`]]
  laps.forEach((t) => {
    for (let s = 0; s <= 12; s++) {
      const [x, y] = point(Math.PI + (s / 12) * Math.PI)
      move.push([t + 0.4 + (s / 12) * 1.1, `transform:translate(${x.toFixed(1)}px,${y.toFixed(1)}px)`])
    }
    for (let s = 0; s <= 12; s++) {
      const [x, y] = point((s / 12) * Math.PI)
      move.push([t + 3.2 + (s / 12) * 1.1, `transform:translate(${x.toFixed(1)}px,${y.toFixed(1)}px)`])
    }
  })
  out += `<g class="${k.frames(move)}"><circle r="11" fill="${c.die}"/></g>`

  const label = (x, y, text, cls, size = 19) => `<text x="${x}" y="${y}" font-size="${size}" text-anchor="middle" class="${cls}">${text}</text>`
  out += label(cx, 70, 'criteria and brief', 'soft') + label(cx, 356, 'report', 'soft')
  out += `<rect x="95" y="160" width="190" height="90" rx="12" fill="${c.chip}" stroke="${c.ink}" stroke-width="2.5"/>` + label(190, 199, 'Evaluator', 'b', 22) + label(190, 226, 'checks it itself', 'soft', 17)

  const casts = [['Team 1', 2, 12.2, 3], ['Team 2', 12.7, 20, 4]]
  casts.forEach(([name, from, to, size]) => {
    out += `<g class="${k.show(from, to < 20 ? to : undefined)}"><rect x="595" y="150" width="190" height="110" rx="12" fill="${c.chip}" stroke="${c.ink}" stroke-width="2.5"/>${label(690, 188, name, 'b', 22)}`
    for (let i = 0; i < size; i++) {
      const x = 690 + (i - (size - 1) / 2) * 36
      const beats = laps.filter((t) => t + 1.5 >= from && t < to).flatMap((t) => [0, 0.5, 1].flatMap((b) => {
        const s = t + 1.6 + b + i * 0.12
        return [[s, 'transform:scale(1)'], [s + 0.15, 'transform:scale(1.35)'], [s + 0.35, 'transform:scale(1)']]
      }))
      out += `<g transform="translate(${x} 224)"><circle class="${k.frames(beats)}" r="${i ? 9 : 12}" fill="${i ? c.soft : c.live}"/></g>`
    }
    out += '</g>'
  })

  const verdict = [
    [6.4, 7.6, 'Not yet: continue', 'b'],
    [11.9, 13.1, 'Wrong way: new team', 'b die'],
    [17.4, 20, 'Accepted', 'b live'],
  ]
  out += `<g class="${k.show(1, 6.2)}">${label(cx, 212, 'Works until it is done', 'soft', 20)}</g>`
  verdict.forEach(([from, to, text, cls]) => {
    out += `<g class="${k.show(from, to >= 20 ? undefined : to + 2.4)}">${label(cx, 212, text, cls, 24)}</g>`
  })
  out += `<g class="${k.show(17.5)}"><path d="M395 262l28 30 62-70" fill="none" stroke="${c.live}" stroke-width="11" stroke-linecap="round" stroke-linejoin="round"/></g>`
  out += label(56, 190, 'task', 'soft')
  return page(c, W, H, 'The evaluator briefs a team, checks its report, and sends it back or replaces it until the result is accepted', k.style(), out)
}

function team(c) {
  const [W, H] = [880, 380]
  const k = clock(16, 14.5)
  const [left, right] = [190, 850]
  const x = (t) => left + ((right - left) * t) / 13
  const rows = [
    ['lead', 0, 13, c.ink, 'builds the page while the others work'],
    ['narrator', 1.5, 6, c.live, 'records samples'],
    ['web-builder', 1.5, 9, c.live, 'sets up payments'],
    ['background job', 3, 11.5, c.die, 'until paid; do sleep 60; done'],
  ]
  let out = grid(c, left, 0, W - left, H)
  rows.slice(1).forEach(([, from, , color], i) => {
    out += `<g class="${k.show(from + 0.4)}"><path d="M${x(from)} 94V${134 + i * 78}" stroke="${color}" stroke-width="2" stroke-dasharray="4 5"/></g>`
  })
  rows.forEach(([name, from, to, color, what], i) => {
    const y = 56 + i * 78
    out += `<text x="24" y="${y + 25}" font-size="19" class="b">${name}</text>`
    out += `<g class="${k.show(from + 0.5, undefined, 0.05)}"><g transform="translate(${x(from)} ${y})"><rect class="${(k.last = k.frames([[from + 0.5, 'transform:scaleX(0)'], [to + 0.5, 'transform:scaleX(1)']]))}" width="${x(to) - x(from)}" height="38" fill="${c.chip}"/><rect class="${k.last}" width="${x(to) - x(from)}" height="38" fill="${color}" opacity=".22"/></g>
<rect x="${x(from)}" y="${y}" width="4" height="38" fill="${color}"/><text x="${x(from) + 14}" y="${y + 25}" font-size="17" class="${i === 3 ? 'mono' : ''}">${what}</text></g>`
    if (i) {
      const top = 56 + 38
      out += `<g class="${k.show(to + 0.5)}"><path d="M${x(to)} ${y + 38}V${top + 8}" stroke="${color}" stroke-width="3"/><path d="M${x(to) - 8} ${top + 12}l8 -11 8 11z" fill="${color}"/><text x="${x(to) + 10}" y="${y - 10}" font-size="16" class="soft">${i === 3 ? 'paid' : 'report'}</text></g>`
    }
  })
  return page(c, W, H, 'The lead keeps working while two subagents and a background job run in parallel and report when they are done', k.style(), out)
}

/** Docker: the agents reach one folder and nothing else of the disk. */
function sandbox(c) {
  const [W, H] = [880, 460]
  const k = clock(18, 12.5)
  const text = (x, y, content, cls = '', size = 18) => `<text x="${x}" y="${y}" font-size="${size}" class="${cls}">${content}</text>`
  let out = grid(c, 0, 72, W, 316)

  // The command appears word by word.
  let x = 28
  const words = ['$', 'docker', 'run', '--rm', '-it', '-v', '.:/work', 'richage/doordie', 'YOUR', 'TASK']
  words.forEach((word, i) => {
    const kind = i === 0 ? 'soft' : word === '.:/work' ? 'live b' : word.includes('/') ? 'b' : ''
    out += `<g class="${k.show(i ? 0.2 + i * 0.13 : 0, undefined, 0.05)}"><text x="${x}" y="45" font-size="21" class="mono ${kind}" textLength="${(word.length * 12.6).toFixed(1)}">${word}</text></g>`
    x += (word.length + 1) * 12.6
  })

  // The computer on the left: files that stay private, and the one folder that is shared.
  out += text(28, 106, 'Your computer', 'soft', 17)
  out += `<rect x="28" y="120" width="270" height="108" rx="10" fill="${c.chip}" stroke="${c.strong}" stroke-width="2"/>`
  out += text(46, 150, 'Everything else', 'b', 19) + text(46, 178, 'Documents, photos,', 'soft', 17) + text(46, 201, 'keys, other projects', 'soft', 17)
  const folder = (left, title, cls) => `<rect x="${left}" y="258" width="270" height="112" rx="10" fill="${c.chip}" stroke="${c.live}" stroke-width="2.5"/>${text(left + 18, 288, title, cls, 19)}`
  out += folder(28, 'This folder', 'b')

  // The container on the right. With --rm it is gone at the end.
  const [open, close] = [1.8, 14]
  const [wall, right] = [534, 852]
  out += `<g class="${k.show(open, close, 0.4)}"><rect x="${wall}" y="88" width="${right - wall}" height="292" rx="16" fill="${c.paper}" stroke="${c.ink}" stroke-width="3"/>${text(wall + 24, 120, 'Container', 'b', 20)}${folder(wall + 24, '/work', 'mono b')}`
  out += `<path d="M298 314H${wall + 24}" stroke="${c.live}" stroke-width="12" opacity=".28"/><path d="M298 314H${wall + 24}" stroke="${c.live}" stroke-width="2.5" stroke-dasharray="3 6"/></g>`

  // An agent tries to leave twice. The wall holds.
  const hits = [8.2, 9.8]
  const dots = [[wall + 70, c.die, 12], [wall + 160, c.live, 11], [wall + 215, c.live, 11], [wall + 270, c.live, 11]]
  dots.forEach(([left, color, r], i) => {
    const steps = [[open + 0.6 + i * 0.12, 'transform:translate(0,0)']]
    if (i) {
      // The others carry their files to the folder.
      const t = 3 + i * 1.3
      steps.push([t, 'transform:translate(0,0)'], [t + 0.5, 'transform:translate(0,62px)'], [t + 0.7, 'transform:translate(0,62px)'], [t + 1.2, 'transform:translate(0,0)'])
    } else {
      hits.forEach((t) => steps.push([t - 0.4, 'transform:translate(0,0)'], [t, `transform:translate(${wall - left + r + 2}px,0)`], [t + 0.35, 'transform:translate(0,0)']))
    }
    out += `<g class="${k.show(open + 0.4 + i * 0.12, close, 0.2)}"><g transform="translate(${left} 180)"><g class="${k.frames(steps)}"><circle r="${r}" fill="${color}"/></g></g></g>`
  })
  hits.forEach((t) => {
    out += `<g class="${k.show(t, t + 0.3, 0.12)}"><path d="M${wall} 142V218" stroke="${c.die}" stroke-width="9" stroke-linecap="round"/></g>`
  })

  // Every file shows up on both sides, because it is the same folder.
  const files = ['app/', 'tests/', 'report.md']
  let shift = 18
  files.forEach((name, i) => {
    const t = 3 + (i + 1) * 1.3 + 0.55
    const chip = (left) => `<rect x="${left}" y="308" width="${name.length * 9.6 + 14}" height="34" rx="6" fill="${c.live}" opacity=".18"/><text x="${left + 7}" y="331" font-size="16" class="mono" textLength="${(name.length * 9.6).toFixed(1)}">${name}</text>`
    out += `<g class="${k.show(t + 0.3)}">${chip(28 + shift)}</g><g class="${k.show(t, close)}">${chip(wall + 24 + shift)}</g>`
    shift += name.length * 9.6 + 22
  })

  const captions = [
    [0, 2.6, 'One command, nothing to install but Docker.', ''],
    [2.8, 7.4, 'The agents work in a container. They share one folder with you.', ''],
    [7.6, 11, 'The rest of your disk is out of reach.', 'die b'],
    [11.2, 13.8, 'Still open to them: the internet, and all that is in the folder.', ''],
    [14.2, 18, 'The container is gone. The result stays.', 'live b'],
  ]
  captions.forEach(([from, to, line, cls]) => {
    out += `<g class="${k.show(from, to >= 18 ? undefined : to, 0.2)}">${text(28, 432, line, cls, 23)}</g>`
  })
  return page(c, W, H, 'Agents in a Docker container share one folder with your computer and cannot reach the rest of the disk; the result stays when the container is gone', k.style(), out)
}

for (const [name, draw] of Object.entries({ story, loop, team, sandbox })) {
  for (const [theme, colors] of Object.entries(themes)) {
    writeFileSync(new URL(`../public/${name}-${theme}.svg`, import.meta.url), draw(colors))
  }
}
