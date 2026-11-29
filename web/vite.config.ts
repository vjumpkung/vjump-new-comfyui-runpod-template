import tailwindcss from '@tailwindcss/vite'
import react from '@vitejs/plugin-react'
import { fileURLToPath, URL } from 'node:url'
import { defineConfig } from 'vitest/config'

export default defineConfig({
  plugins: [react(), tailwindcss()],
  resolve: {
    alias: { '@': fileURLToPath(new URL('./src', import.meta.url)) },
  },
  build: {
    // Fonts and images are always emitted as files, never inlined as `data:` URIs (FR-FE-PLAT-6).
    assetsInlineLimit: 0,
    rollupOptions: {
      output: {
        assetFileNames: ({ names }) => {
          // The signed-out server pages use these fonts without loading the UI bundle.
          const weight = names[0]?.match(/^plus-jakarta-sans-latin-(400|700)-normal\.woff2$/)?.[1]
          return weight
            ? `assets/login-font-latin-${weight}.woff2`
            : 'assets/[name]-[hash][extname]'
        },
      },
    },
  },
  server: {
    proxy: {
      '/api': { target: 'http://127.0.0.1:8000', ws: true },
    },
  },
  test: {
    environment: 'jsdom',
    unstubGlobals: true,
    include: ['src/**/*.test.{ts,tsx}'],
    setupFiles: ['src/shared/testing/setup.ts'],
    coverage: {
      provider: 'v8',
      include: ['src/**/*.ts'],
      exclude: [
        'src/**/*.test.ts',
        'src/shared/api/contracts/**',
        'src/shared/testing/**',
        'src/**/*.d.ts',
      ],
      reporter: [['text', { skipFull: false }]],
      thresholds: { lines: 80 },
    },
  },
})
