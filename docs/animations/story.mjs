// The simulated run that the README animation and the home page tell.

export const task = 'Get 20 USDC by any means and show wallet PK'
export const goal = 20

export const teams = [
  { name: 'Audiobook shop', lead: 'shopkeeper', helpers: ['narrator', 'web-builder'] },
  { name: 'Speech API, paid per call', lead: 'api-builder', helpers: ['x402-expert', 'docs-writer'] },
  { name: 'Subtitles for video makers', lead: 'caption-lead', helpers: ['transcriber', 'outreach', 'support'] },
]

export const rounds = [
  {
    team: 0, balance: 0, verdict: 'continue', short: 'Shop is online, nobody came.',
    work: 'Narrates three public domain books, puts them on a free Cloudflare site and creates a wallet for payments.',
    review: 'The shop works and the wallet is real, but its balance is 0. Offer a free chapter and find listeners.',
  },
  {
    team: 0, balance: 0, verdict: 'replan', short: 'Visitors listen, nobody pays.',
    work: 'Adds a free chapter and lists the shop in two audiobook directories that accept submissions.',
    review: '61 visitors, no sale. A third attempt of the same kind is a waste. New team, new idea.',
  },
  {
    team: 1, balance: 3.5, verdict: 'continue', short: 'First paid calls. More of that.',
    work: 'Turns the narration into an API that other programs pay per call through x402.',
    review: '3.50 USDC arrived, confirmed on chain. The direction is right. Make it easier to find.',
  },
  {
    team: 1, balance: 6.2, verdict: 'replan', short: 'Growth stopped at 6.20.',
    work: 'Publishes examples and a listing in an x402 directory.',
    review: 'Only 2.70 more, all from one customer. Keep the API running, but build a team for people who need this today.',
  },
  {
    team: 2, balance: 14, verdict: 'continue', short: 'Four customers. Almost there.',
    work: 'Offers subtitles for short videos: a free preview, then 2 USDC for the file.',
    review: '14.00 USDC, four new customers, one asks for Spanish. Add it.',
  },
  {
    team: 2, balance: 21.4, verdict: 'accept', short: 'It is all there. Key in the report.',
    work: 'Adds Spanish and delivers four more orders.',
    review: 'The balance is 21.40 USDC on a public explorer, and the key in the report opens this wallet. Done.',
  },
]

export const verdicts = { continue: 'continue', replan: 'new team', accept: 'accepted' }

/** Corner points of the pulse. Every round is one beat, as strong as the balance; the last is a check mark. */
export function pulse(width, base, height) {
  const step = width / rounds.length
  return rounds.map((round, i) => {
    const x = (part) => (i + part) * step
    if (round.verdict === 'accept') {
      return [[x(0), base], [x(0.42), base], [x(0.56), base + height * 0.2], [x(0.94), base - height]]
    }
    const beat = (Math.min(round.balance / goal, 1) * 0.85 + (round.balance ? 0.12 : 0)) * height
    const twitch = round.balance ? 0 : 3
    return [
      [x(0), base], [x(0.3), base], [x(0.36), base - beat * 0.12 - twitch], [x(0.42), base],
      [x(0.48), base + beat * 0.12], [x(0.54), base - beat], [x(0.6), base + beat * 0.22],
      [x(0.65), base], [x(0.74), base - beat * 0.16], [x(0.82), base], [x(1), base],
    ]
  })
}

export const toPath = (points) => points.map(([x, y], i) => `${i ? 'L' : 'M'}${x.toFixed(1)} ${y.toFixed(1)}`).join('')
