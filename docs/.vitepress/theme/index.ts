import '@fontsource-variable/archivo/wdth.css'
import '@fontsource-variable/martian-mono'
import DefaultTheme from 'vitepress/theme-without-fonts'
import type { Theme } from 'vitepress'
import { h } from 'vue'
import Animation from './Animation.vue'
import Home from './Home.vue'
import ReadingPulse from './ReadingPulse.vue'
import './style.css'

export default {
  extends: DefaultTheme,
  Layout: () => h(DefaultTheme.Layout, null, { 'layout-top': () => h(ReadingPulse) }),
  enhanceApp({ app }) {
    app.component('Animation', Animation)
    app.component('Home', Home)
  },
} satisfies Theme
