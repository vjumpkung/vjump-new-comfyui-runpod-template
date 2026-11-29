import './globals.css'

import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { StrictMode } from 'react'
import { createRoot } from 'react-dom/client'

import { initTheme } from '@/shared/lib/theme'

import { App } from './App'

// Composition root (FR-FE-PLAT-5). The WebSocket connection is opened from PH2 (D-37):
// `/api/v1/ws` does not exist yet, and a failed connect would log a console error.
const queryClient = new QueryClient()

initTheme()

const container = document.getElementById('root')
if (!container) throw new Error('index.html has no #root element')

createRoot(container).render(
  <StrictMode>
    <QueryClientProvider client={queryClient}>
      <App />
    </QueryClientProvider>
  </StrictMode>,
)
