import './globals.css'

import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { StrictMode } from 'react'
import { createRoot } from 'react-dom/client'

import { initLocale } from '@/shared/i18n/locale'
import { initTheme } from '@/shared/lib/theme'

import { App } from './App'
import { createManagerState } from './manager-state'

const queryClient = new QueryClient({ defaultOptions: { queries: { retry: 1 } } })
const manager = createManagerState(queryClient)

initTheme()
initLocale()

const container = document.getElementById('root')
if (!container) throw new Error('index.html has no #root element')

const connection = manager.connect()
import.meta.hot?.dispose(() => connection.close())

createRoot(container).render(
  <StrictMode>
    <QueryClientProvider client={queryClient}>
      <App manager={manager} />
    </QueryClientProvider>
  </StrictMode>,
)
