import { defineConfig } from 'vitepress'

const repo = 'https://github.com/npx-DoOrDie/DoOrDie'
const site = 'https://npx-doordie.github.io/DoOrDie/'
const description = 'Give it a task and leave. Agents work on it until an independent evaluator has checked that it is done.'

export default defineConfig({
  title: 'doordie',
  description,
  lang: 'en-US',
  base: '/DoOrDie/',
  cleanUrls: true,
  lastUpdated: true,
  sitemap: { hostname: site },
  head: [
    ['link', { rel: 'icon', type: 'image/svg+xml', href: '/DoOrDie/logo.svg' }],
    ['link', { rel: 'icon', type: 'image/png', sizes: '32x32', href: '/DoOrDie/favicon-32.png' }],
    ['link', { rel: 'apple-touch-icon', href: '/DoOrDie/apple-touch-icon.png' }],
    ['meta', { name: 'theme-color', content: '#fff9f8', media: '(prefers-color-scheme: light)' }],
    ['meta', { name: 'theme-color', content: '#111827', media: '(prefers-color-scheme: dark)' }],
    ['meta', { property: 'og:type', content: 'website' }],
    ['meta', { property: 'og:title', content: 'doordie' }],
    ['meta', { property: 'og:description', content: description }],
    ['meta', { property: 'og:image', content: `${site}social.png` }],
    ['meta', { name: 'twitter:card', content: 'summary_large_image' }],
  ],
  markdown: { theme: { light: 'github-light-high-contrast', dark: 'github-dark-dimmed' } },
  themeConfig: {
    logo: '/logo.svg',
    search: { provider: 'local' },
    socialLinks: [{ icon: 'github', link: repo }],
    nav: [
      { text: 'Guide', link: '/guide/start', activeMatch: '/guide/' },
      { text: 'Reference', link: '/reference/cli', activeMatch: '/reference/' },
    ],
    sidebar: [
      {
        text: 'Guide',
        items: [
          { text: 'Get started', link: '/guide/start' },
          { text: 'How a run works', link: '/guide/how-it-works' },
          { text: 'Write a good task', link: '/guide/tasks' },
          { text: 'Long runs', link: '/guide/long-runs' },
          { text: 'Stay safe', link: '/guide/safety' },
        ],
      },
      {
        text: 'Your files',
        items: [
          { text: 'Agents', link: '/guide/agents' },
          { text: 'Skills', link: '/guide/skills' },
          { text: 'MCP servers', link: '/guide/mcp' },
        ],
      },
      {
        text: 'Reference',
        items: [
          { text: 'Command line', link: '/reference/cli' },
          { text: 'Settings', link: '/reference/settings' },
          { text: 'Tools', link: '/reference/tools' },
        ],
      },
    ],
    outline: { level: [2, 3] },
    editLink: { pattern: `${repo}/edit/main/docs/:path`, text: 'Edit this page' },
    footer: { message: 'MIT License' },
    notFound: {
      title: 'Flatline',
      quote: 'There is no page at this address.',
      linkText: 'Go to the start page',
    },
  },
})
