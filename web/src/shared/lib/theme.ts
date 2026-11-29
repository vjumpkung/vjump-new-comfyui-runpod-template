import { create } from 'zustand'

import { DARK_QUERY, matchesMedia, usePrefersDark } from './media'

/** The two themes the shell can show. */
export type ResolvedTheme = 'light' | 'dark'

interface ThemeState {
  /** The user's explicit choice; `null` follows the system preference. Not persisted (PH2). */
  override: ResolvedTheme | null
  /** Switches to the opposite of the theme currently shown. */
  toggle: () => void
}

/** The theme to show: the override when set, otherwise the system preference. */
export function resolveTheme(override: ResolvedTheme | null, prefersDark: boolean): ResolvedTheme {
  return override ?? (prefersDark ? 'dark' : 'light')
}

/** Client theme state (Zustand). */
export const useThemeStore = create<ThemeState>()((set) => ({
  override: null,
  toggle: () =>
    set((state) => ({
      override:
        resolveTheme(state.override, matchesMedia(DARK_QUERY)) === 'dark' ? 'light' : 'dark',
    })),
}))

/** The theme currently shown; reacts to the override and to system changes. */
export function useResolvedTheme(): ResolvedTheme {
  const override = useThemeStore((state) => state.override)
  const prefersDark = usePrefersDark()
  return resolveTheme(override, prefersDark)
}

/**
 * Applies `.dark` on `<html>`. Transitions are disabled for one frame so the whole page
 * changes at once (DESIGN.md, Motion).
 */
export function applyTheme(resolved: ResolvedTheme): void {
  const root = document.documentElement
  const dark = resolved === 'dark'
  if (root.classList.contains('dark') === dark) return
  root.classList.add('theme-switching')
  root.classList.toggle('dark', dark)
  // Reading a computed style flushes the class change before the guard is lifted.
  window.getComputedStyle(root).getPropertyValue('color')
  window.requestAnimationFrame(() => root.classList.remove('theme-switching'))
}

/** Applies the starting theme before the first render. */
export function initTheme(): void {
  const { override } = useThemeStore.getState()
  applyTheme(resolveTheme(override, matchesMedia(DARK_QUERY)))
}
