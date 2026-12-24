<script setup lang="ts">
// Reading progress as a pulse: one beat per section, a check mark at the end of the page.
import { useData, useRoute } from 'vitepress'
import { nextTick, onBeforeUnmount, onMounted, ref, watch } from 'vue'

const route = useRoute()
const { frontmatter, page } = useData()
const path = ref('')
const width = ref(0)
const progress = ref(0)
let observer: ResizeObserver | undefined

const shown = () => frontmatter.value.layout !== 'page' && !page.value.isNotFound

function draw() {
  const doc = document.querySelector('.vp-doc')
  const room = document.documentElement.scrollHeight - innerHeight
  width.value = document.documentElement.clientWidth
  if (!doc || room < 200) {
    path.value = ''
    return
  }
  const end = width.value - 40
  let line = 'M0 16'
  let last = 0
  for (const heading of doc.querySelectorAll('h2')) {
    const top = heading.getBoundingClientRect().top + scrollY - 140
    const x = Math.min(top / room, 1) * end
    if (x < last + 40 || x > end - 40) continue
    line += `H${x - 12}l4-3 3 3 3 3 4-15 4 19 3-7 4-3 4 3`
    last = x
  }
  path.value = `${line}H${end}l8 7 22-20`
  scroll()
}

function scroll() {
  const room = document.documentElement.scrollHeight - innerHeight
  progress.value = room > 0 ? Math.min(scrollY / room, 1) : 0
}

onMounted(() => {
  addEventListener('scroll', scroll, { passive: true })
  observer = new ResizeObserver(draw)
  observer.observe(document.body)
})
onBeforeUnmount(() => {
  removeEventListener('scroll', scroll)
  observer?.disconnect()
})
watch(() => route.path, () => nextTick(draw))
</script>

<template>
  <svg v-if="shown() && path" class="reading-pulse" :viewBox="`0 0 ${width} 26`" aria-hidden="true">
    <defs>
      <clipPath id="read"><rect :width="progress * width" height="26" /></clipPath>
    </defs>
    <path :d="path" class="ahead" />
    <path :d="path" class="done" :class="{ end: progress > 0.99 }" clip-path="url(#read)" />
  </svg>
</template>

<style scoped>
.reading-pulse {
  position: fixed;
  z-index: 31;
  top: calc(var(--vp-nav-height) + var(--vp-layout-top-height, 0px) - 17px);
  left: 0;
  width: 100%;
  height: 26px;
  pointer-events: none;
}
path { fill: none; stroke-width: 2; stroke-linejoin: round; stroke-linecap: round; }
.ahead { stroke: var(--grid-strong); }
.done { stroke: var(--die); transition: stroke 0.3s; }
.done.end { stroke: var(--live); }
@media (max-width: 959px) { .reading-pulse { display: none; } }
@media print { .reading-pulse { display: none; } }
</style>
