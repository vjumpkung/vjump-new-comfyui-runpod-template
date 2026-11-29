import { create } from 'zustand'

import { DARK_QUERY, matchesMedia, usePrefersDark } from './media'

export type ResolvedTheme = 'light' | 'dark'
const STORAGE_KEY = 'resource-manager.theme'

interface ThemeState {
  override: ResolvedTheme | null
  setTheme: (override: ResolvedTheme | null) => void
  toggle: () => void
}

export function resolveTheme(override: ResolvedTheme | null, prefersDark: boolean): ResolvedTheme {
  return override ?? (prefersDark ? 'dark' : 'light')
}

function readTheme(): ResolvedTheme | null {
  try {
    const value = localStorage.getItem(STORAGE_KEY)
    return value === 'light' || value === 'dark' ? value : null
  } catch {
    return null
  }
}

export const useThemeStore = create<ThemeState>()((set, get) => ({
  override: null,
  setTheme: (override) => {
    set({ override })
    try {
      if (override === null) localStorage.removeItem(STORAGE_KEY)
      else localStorage.setItem(STORAGE_KEY, override)
    } catch {
      // The current tab keeps the preference when storage is unavailable.
    }
  },
  toggle: () => {
    const { override, setTheme } = get()
    const current = resolveTheme(override, matchesMedia(DARK_QUERY))
    setTheme(current === 'dark' ? 'light' : 'dark')
  },
}))

export function useResolvedTheme(): ResolvedTheme {
  const override = useThemeStore((state) => state.override)
  const prefersDark = usePrefersDark()
  return resolveTheme(override, prefersDark)
}

/** Apply .dark in one frame without a transition across themes. */
export function applyTheme(resolved: ResolvedTheme): void {
  const root = document.documentElement
  const dark = resolved === 'dark'
  if (root.classList.contains('dark') === dark) return
  root.classList.add('theme-switching')
  root.classList.toggle('dark', dark)
  window.getComputedStyle(root).getPropertyValue('color')
  window.requestAnimationFrame(() => root.classList.remove('theme-switching'))
}

export function initTheme(): void {
  const override = readTheme()
  useThemeStore.setState({ override })
  applyTheme(resolveTheme(override, matchesMedia(DARK_QUERY)))
}
