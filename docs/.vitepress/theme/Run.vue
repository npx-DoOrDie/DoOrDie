<script setup lang="ts">
// The simulated run, round by round.
import { computed, onBeforeUnmount, onMounted, ref } from 'vue'
import { goal, pulse, rounds, task, teams, toPath, verdicts } from '../../animations/story.mjs'

const current = ref(0)
const playing = ref(false)
let timer: ReturnType<typeof setInterval> | undefined

const width = 1200
const lines = pulse(width, 190, 160).map(toPath)
const step = width / rounds.length
const round = computed(() => rounds[current.value])
const team = computed(() => teams[round.value.team])

function stop() {
  clearInterval(timer)
  playing.value = false
}
function play() {
  if (current.value === rounds.length - 1) current.value = 0
  playing.value = true
  clearInterval(timer)
  timer = setInterval(() => {
    if (current.value === rounds.length - 1) stop()
    else current.value++
  }, 4200)
}
function pick(index: number) {
  stop()
  current.value = index
}
function key(event: KeyboardEvent) {
  const by = { ArrowRight: 1, ArrowLeft: -1 }[event.key]
  if (!by) return
  event.preventDefault()
  pick((current.value + by + rounds.length) % rounds.length)
  ;(event.currentTarget as HTMLElement).querySelectorAll('button')[current.value].focus()
}

onMounted(() => {
  if (matchMedia('(prefers-reduced-motion: reduce)').matches) current.value = rounds.length - 1
  else play()
})
onBeforeUnmount(stop)
</script>

<template>
  <section class="run" aria-label="A simulated run">
    <p class="command">
      <span class="prompt">$</span> <b>npx doordie</b> {{ task }}
      <button class="play" type="button" @click="playing ? stop() : play()">{{ playing ? 'Pause' : 'Play' }}</button>
    </p>
    <div class="strip">
      <svg :viewBox="`0 0 ${width} 230`" preserveAspectRatio="none" aria-hidden="true"
        :style="{ clipPath: `inset(0 ${100 - ((current + 1) / rounds.length) * 100}% 0 0)` }">
        <path v-for="(line, i) in lines" :key="i" :d="line" vector-effect="non-scaling-stroke"
          :class="rounds[i].balance ? 'live' : 'die'" />
      </svg>
      <div class="rounds" role="tablist" aria-label="Rounds" @keydown="key">
        <button v-for="(r, i) in rounds" :key="i" type="button" role="tab" :id="`round-${i}`" aria-controls="round"
          :aria-selected="i === current" :tabindex="i === current ? 0 : -1" :class="[r.verdict, { past: i <= current }]"
          @click="pick(i)">
          <span class="name"><span class="long">Round </span>{{ i + 1 }}</span>
          <span class="verdict">{{ verdicts[r.verdict] }}</span>
        </button>
      </div>
    </div>
    <div id="round" class="detail" role="tabpanel" :aria-labelledby="`round-${current}`">
      <div>
        <h3>{{ team.name }}</h3>
        <p>{{ round.work }}</p>
        <p class="files"><code v-for="name in [team.lead, ...team.helpers]" :key="name">{{ name }}.md</code></p>
      </div>
      <div>
        <h3>Evaluator</h3>
        <p>{{ round.review }}</p>
      </div>
      <div class="wallet" :class="{ full: round.balance >= goal }">
        <h3>Wallet</h3>
        <p class="balance">{{ round.balance.toFixed(2) }} <small>of {{ goal }} USDC</small></p>
        <div class="bar"><i :style="{ transform: `scaleX(${Math.min(round.balance / goal, 1)})` }" /></div>
      </div>
    </div>
    <p class="note">This run is a simulation that shows the mechanism. Real results depend on the task, the model and what you give the agents access to.</p>
  </section>
</template>

<style scoped>
.command { display: flex; flex-wrap: wrap; align-items: center; gap: 0 0.6em; margin: 0 0 14px; font: 500 15px/1.6 var(--vp-font-family-mono); }
.prompt { color: var(--vp-c-text-2); }
.play { margin-left: auto; padding: 4px 14px; border: 1px solid var(--grid-strong); border-radius: 6px; font: 600 14px var(--vp-font-family-base); background: var(--vp-c-bg); }
.play:hover { border-color: var(--vp-c-text-1); }
.strip { position: relative; margin: 0 calc(50% - 50vw); padding: 0; --grid-strong: var(--grid-line); background-color: var(--paper); border-block: 1px solid var(--grid-strong); }
svg { display: block; width: 100%; height: 230px; transition: clip-path 1.6s linear; }
path { fill: none; stroke-width: 3.5; stroke-linejoin: round; stroke-linecap: round; }
path.live { stroke: var(--live); }
path.die { stroke: var(--die); }
path:last-child { stroke-width: 7; }
.rounds { position: absolute; inset: 0; display: grid; grid-template-columns: repeat(6, 1fr); }
.rounds button { display: flex; flex-direction: column; align-items: flex-start; padding: 12px 14px; text-align: left; border-left: 1px solid transparent; }
.rounds button + button { border-left-color: var(--grid-strong); }
.rounds button:hover { background: color-mix(in srgb, var(--vp-c-text-1) 4%, transparent); }
.rounds button[aria-selected='true'] { box-shadow: inset 0 4px var(--vp-c-text-1); }
.rounds button:focus-visible { outline: 3px solid var(--vp-c-brand-1); outline-offset: -3px; }
.name { font-size: 14px; color: var(--vp-c-text-2); }
.verdict { font-weight: 700; visibility: hidden; }
.past .verdict { visibility: visible; }
.replan .verdict { color: var(--die); }
.accept .verdict { color: var(--live); }
.detail { display: grid; grid-template-columns: 1.25fr 1.25fr 1fr; gap: 40px; min-height: 190px; padding-top: 26px; }
h3 { margin: 0 0 8px; font-size: 20px; font-weight: 700; font-stretch: 112%; }
.detail p { margin: 0; line-height: 1.55; }
.files { display: flex; flex-wrap: wrap; gap: 6px; padding-top: 12px; }
.files code { padding: 3px 8px; border-radius: 5px; font-size: 12px; background: var(--vp-code-bg); }
.detail .balance { font-size: 40px; font-weight: 750; font-stretch: 118%; line-height: 1.15; font-variant-numeric: tabular-nums; }
.balance small { font-size: 16px; font-weight: 500; font-stretch: 100%; color: var(--vp-c-text-2); }
.bar { height: 8px; margin-top: 12px; border-radius: 4px; overflow: hidden; background: var(--grid-strong); }
.bar i { display: block; height: 100%; background: var(--live); transform-origin: left; transition: transform 0.6s; }
.full .balance { color: var(--live); }
.note { margin-top: 22px; font-size: 14px; color: var(--vp-c-text-2); }
@media (max-width: 760px) {
  .long { display: none; }
  .rounds button { padding: 10px 6px; }
  .verdict { font-size: 11px; line-height: 1.2; }
  svg { height: 180px; }
  .detail { grid-template-columns: 1fr; gap: 22px; min-height: 480px; align-content: start; }
}
@media (prefers-reduced-motion: reduce) { svg, .bar i { transition: none; } }
</style>
