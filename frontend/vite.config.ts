import { fileURLToPath, URL } from 'node:url'

import { defineConfig } from 'vite'
import react from '@vitejs/plugin-react'
import { VitePWA } from 'vite-plugin-pwa'

// https://vite.dev/config/
export default defineConfig({
  plugins: [
    react(),
    VitePWA({
      registerType: 'prompt',
      includeAssets: [
        'icons/favicon.ico',
        'icons/knowledgeos.svg',
        'icons/apple-touch-icon-180x180.png',
      ],
      manifest: {
        name: 'KnowledgeOS',
        short_name: 'KnowledgeOS',
        description: 'Filesystem-first Markdown workspace for humans and AI agents',
        id: '/',
        lang: 'ko',
        theme_color: '#16221b',
        background_color: '#f4f1e8',
        display: 'standalone',
        start_url: '/',
        scope: '/',
        icons: [
          {
            src: '/icons/pwa-192x192.png',
            sizes: '192x192',
            type: 'image/png',
          },
          {
            src: '/icons/pwa-512x512.png',
            sizes: '512x512',
            type: 'image/png',
          },
          {
            src: '/icons/maskable-icon-512x512.png',
            sizes: '512x512',
            type: 'image/png',
            purpose: 'maskable',
          },
        ],
      },
      workbox: {
        globPatterns: ['**/*.{js,css,html,ico,png,svg}'],
        navigateFallback: 'index.html',
      },
    }),
  ],
  server: {
    proxy: {
      '/api': {
        target: process.env.VITE_BACKEND_ORIGIN || 'http://127.0.0.1:3000',
        changeOrigin: true,
      },
    },
  },
  build: {
    rollupOptions: {
      output: {
        manualChunks(id) {
          if (!id.includes('node_modules')) {
            return undefined
          }
          if (
            id.includes('/@codemirror/lang-') ||
            id.includes('/@codemirror/language/') ||
            id.includes('/@lezer/')
          ) {
            return 'codemirror-langs'
          }
          if (
            id.includes('/@codemirror/') ||
            id.includes('/codemirror/') ||
            id.includes('/crelt/') ||
            id.includes('/style-mod/') ||
            id.includes('/w3c-keyname/')
          ) {
            return 'codemirror-core'
          }
          if (
            id.includes('/markdown-it/') ||
            id.includes('/dompurify/') ||
            id.includes('/entities/') ||
            id.includes('/linkify-it/') ||
            id.includes('/mdurl/') ||
            id.includes('/uc.micro/') ||
            id.includes('/punycode')
          ) {
            return 'markdown-preview'
          }
          if (
            id.includes('/react/') ||
            id.includes('/react-dom/') ||
            id.includes('/react-router/') ||
            id.includes('/scheduler/')
          ) {
            return 'react-vendor'
          }
          return undefined
        },
      },
    },
  },
  resolve: {
    alias: {
      '@': fileURLToPath(new URL('./src', import.meta.url)),
    },
  },
})
