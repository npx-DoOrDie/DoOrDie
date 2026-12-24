<script setup lang="ts">
import { withBase } from 'vitepress'
import { ref } from 'vue'
import Animation from './Animation.vue'
import Run from './Run.vue'

const ways = [
  ['Docker', 'docker run --rm -it -v .:/work richage/doordie YOUR TASK'],
  ['npx', 'npx doordie YOUR TASK'],
  ['uvx', 'uvx doordie YOUR TASK'],
  ['Cargo', 'cargo install doordie'],
]
const way = ref(0)
const copied = ref(false)

async function copy() {
  await navigator.clipboard.writeText(ways[way.value][1])
  copied.value = true
  setTimeout(() => (copied.value = false), 1500)
}
</script>

<template>
  <div class="home"><div class="inner">
    <header>
      <h1>Do <span>or</span> die.</h1>
      <div class="intro">
        <p>Give it a task and leave. Agents work on it until an independent evaluator has checked that it is done.</p>
        <div class="ways">
          <div class="tabs" role="group" aria-label="Ways to run">
            <button v-for="([name], i) in ways" :key="name" type="button" :aria-pressed="way === i" @click="way = i">{{ name }}</button>
          </div>
          <div class="line">
            <code>{{ ways[way][1] }}</code>
            <button type="button" @click="copy">{{ copied ? 'Copied' : 'Copy' }}</button>
          </div>
        </div>
        <a class="start" :href="withBase('/guide/start')">Get started</a>
      </div>
    </header>

    <Run />

    <section class="split">
      <div>
        <h2>It does not believe its own agents</h2>
        <p>Before the work starts, the evaluator turns your task into criteria that can be checked. After every round a fresh evaluator, which has not seen the work, checks each of them itself.</p>
        <p>If the result falls short, the team goes back to work. If the idea was wrong, the team is replaced.</p>
        <a :href="withBase('/guide/how-it-works')">How a run works</a>
      </div>
      <Animation name="loop" alt="The evaluator briefs a team, checks its report, and sends it back or replaces it until the result is accepted" :width="880" :height="420" />
    </section>

    <section class="split">
      <div>
        <h2>It stays in its box</h2>
        <p>With Docker, the agents get one folder and nothing else of your disk. When they are done, the container is gone and the result is in your folder.</p>
        <a :href="withBase('/guide/safety')">Stay safe</a>
      </div>
      <Animation name="sandbox" alt="Agents in a Docker container share one folder with your computer and cannot reach the rest of the disk; the result stays when the container is gone" :width="880" :height="460" />
    </section>

    <section class="split files">
      <div>
        <h2>Every word it says is in a file you can edit</h2>
        <p>The evaluator writes its teams into your folder as plain Markdown. Read them, change them, keep the good ones for the next task.</p>
        <a :href="withBase('/guide/agents')">Agents</a>
      </div>
      <dl>
        <div><dt>agents/evaluator.md</dt><dd>the judge, yours to rewrite</dd></div>
        <div><dt>agents/shopkeeper.md</dt><dd>one agent: a few settings and its system prompt</dd></div>
        <div><dt>skills/x402/SKILL.md</dt><dd>knowledge, loaded when an agent needs it</dd></div>
        <div><dt>mcp.json</dt><dd>MCP servers, with sign-in through the browser</dd></div>
        <div><dt>doordie.json</dt><dd>limits, tool descriptions, everything else it says</dd></div>
      </dl>
    </section>

    <section class="last">
      <h2>One file, about a megabyte</h2>
      <p>A single native program for Linux, macOS and Windows. It works with any OpenAI-compatible API and needs nothing else installed.</p>
      <a class="start" :href="withBase('/guide/start')">Get started</a>
    </section>
  </div></div>
</template>

<style scoped>
.home { overflow-x: clip; }
.inner { max-width: 1200px; margin: 0 auto; padding: 0 24px 96px; }
header { display: grid; grid-template-columns: 1.15fr 1fr; gap: 56px; align-items: end; padding: 72px 0 64px; }
h1 { font-size: clamp(72px, 11.5vw, 156px); font-weight: 850; font-stretch: 125%; line-height: 0.86; letter-spacing: -0.045em; }
h1 span { font-weight: 300; font-stretch: 75%; letter-spacing: -0.02em; color: var(--die); }
.intro > p { max-width: 30em; font-size: 20px; line-height: 1.5; }
.ways { margin: 22px 0 18px; border: 1px solid var(--grid-strong); border-radius: 10px; overflow: hidden; background: var(--paper); }
.tabs { display: flex; border-bottom: 1px solid var(--grid-strong); }
.tabs button { padding: 9px 16px; font-size: 15px; font-weight: 600; color: var(--vp-c-text-2); }
.tabs button[aria-pressed='true'] { color: var(--vp-c-text-1); box-shadow: inset 0 -3px var(--die); }
.line { display: flex; align-items: center; gap: 12px; padding: 14px 16px; }
.line code { flex: 1; min-width: 0; font-size: 14px; line-height: 1.55; overflow-wrap: anywhere; }
.line button { padding: 4px 12px; border: 1px solid var(--grid-strong); border-radius: 6px; font-size: 14px; font-weight: 600; background: var(--vp-c-bg); }
.line button:hover { border-color: var(--vp-c-text-1); }
.start { display: inline-block; padding: 11px 22px; border-radius: 8px; font-weight: 700; color: var(--vp-c-bg); background: var(--vp-c-text-1); }
.start:hover { background: var(--vp-c-brand-1); }
.split { display: grid; grid-template-columns: 1fr 1.4fr; gap: 64px; align-items: center; padding-top: 104px; }
h2 { font-size: clamp(28px, 3.4vw, 42px); font-weight: 800; font-stretch: 116%; line-height: 1.08; letter-spacing: -0.02em; text-wrap: balance; }
.split p, .last p { max-width: 34em; margin-top: 16px; font-size: 17px; line-height: 1.6; }
.split div > a { display: inline-block; margin-top: 16px; font-weight: 700; text-decoration: underline; text-underline-offset: 4px; text-decoration-color: var(--die); }
.split :deep(.animation) { margin: 0; }
dl { border-top: 1px solid var(--grid-strong); }
dl div { display: grid; grid-template-columns: 15.5em 1fr; gap: 20px; padding: 13px 0; border-bottom: 1px solid var(--grid-strong); }
dt { font: 500 14px/1.6 var(--vp-font-family-mono); }
dd { line-height: 1.5; color: var(--vp-c-text-2); }
.last { padding-top: 104px; }
.last .start { margin-top: 24px; }
a:focus-visible, button:focus-visible { outline: 3px solid var(--vp-c-brand-1); outline-offset: 2px; }
@media (max-width: 860px) {
  header { grid-template-columns: 1fr; gap: 32px; padding: 40px 0 44px; }
  .split { grid-template-columns: minmax(0, 1fr); gap: 28px; padding-top: 72px; }
  dl div { grid-template-columns: 1fr; gap: 2px; }
}
</style>
