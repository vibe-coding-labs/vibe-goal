/// <reference types="node" />
import { defineConfig } from 'vite'
import react from '@vitejs/plugin-react'

// GitHub Pages 项目页部署在 /vibe-goal/ 下；本地 dev/preview 可 VITE_BASE=./ 覆盖。
export default defineConfig({
  base: process.env.VITE_BASE ?? '/vibe-goal/',
  plugins: [react()],
  build: {
    target: 'es2022',
    assetsInlineLimit: 0,
  },
})
