<script setup lang="ts">
import { withBase } from 'vitepress'

defineProps<{ name: string; alt: string; width: number; height: number }>()
</script>

<template>
  <figure class="animation">
    <img class="for-light" :src="withBase(`/${name}-light.svg`)" :alt :width :height />
    <img class="for-dark" :src="withBase(`/${name}-dark.svg`)" :alt :width :height />
  </figure>
</template>

<style scoped>
.animation { margin: 24px 0; }
img { width: 100%; height: auto; border-radius: 12px; }
.for-dark, .dark .for-light { display: none; }
.dark .for-dark { display: block; }
</style>
