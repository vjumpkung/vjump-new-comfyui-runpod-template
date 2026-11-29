import { act, renderHook } from '@testing-library/react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import { installMatchMedia } from '@/shared/testing/match-media'

import { DARK_QUERY } from './media'
import { applyTheme, initTheme, resolveTheme, useResolvedTheme, useThemeStore } from './theme'

const root = document.documentElement

function nextFrame(): Promise<void> {
  return new Promise((resolve) => {
    window.requestAnimationFrame(() => resolve())
  })
}

beforeEach(() => {
  root.classList.remove('dark', 'theme-switching')
  window.localStorage.clear()
  useThemeStore.setState({ override: null })
})

afterEach(() => {
  vi.unstubAllGlobals()
})

describe('resolveTheme', () => {
  it('prefers the override over the system preference', () => {
    expect(resolveTheme('light', true)).toBe('light')
    expect(resolveTheme('dark', false)).toBe('dark')
  })

  it('falls back to the system preference', () => {
    expect(resolveTheme(null, true)).toBe('dark')
    expect(resolveTheme(null, false)).toBe('light')
  })
})

describe('theme store', () => {
  it('toggles to the opposite of the system theme first', () => {
    installMatchMedia({ [DARK_QUERY]: true })
    useThemeStore.getState().toggle()
    expect(useThemeStore.getState().override).toBe('light')
    useThemeStore.getState().toggle()
    expect(useThemeStore.getState().override).toBe('dark')
  })

  it('persists an explicit choice and clears it in system mode', () => {
    installMatchMedia({ [DARK_QUERY]: false })
    expect(useThemeStore.getState().override).toBeNull()
    useThemeStore.getState().toggle()
    expect(useThemeStore.getState().override).toBe('dark')
    expect(window.localStorage.getItem('resource-manager.theme')).toBe('dark')
    useThemeStore.getState().setTheme(null)
    expect(window.localStorage.getItem('resource-manager.theme')).toBeNull()
  })
})

describe('useResolvedTheme', () => {
  it('follows the system preference until overridden', () => {
    const media = installMatchMedia({ [DARK_QUERY]: false })
    const { result } = renderHook(() => useResolvedTheme())
    expect(result.current).toBe('light')

    act(() => media.set(DARK_QUERY, true))
    expect(result.current).toBe('dark')

    act(() => useThemeStore.getState().toggle())
    expect(result.current).toBe('light')

    // An override wins over later system changes.
    act(() => media.set(DARK_QUERY, false))
    expect(result.current).toBe('light')
  })
})

describe('applyTheme', () => {
  it('sets .dark and lifts the transition guard after one frame', async () => {
    applyTheme('dark')
    expect(root.classList.contains('dark')).toBe(true)
    expect(root.classList.contains('theme-switching')).toBe(true)

    await nextFrame()
    expect(root.classList.contains('theme-switching')).toBe(false)

    applyTheme('light')
    expect(root.classList.contains('dark')).toBe(false)
    await nextFrame()
  })

  it('does nothing when the theme is already applied', () => {
    applyTheme('light')
    expect(root.classList.contains('theme-switching')).toBe(false)
  })
})

describe('initTheme', () => {
  it('restores the saved override', () => {
    installMatchMedia({ [DARK_QUERY]: true })
    window.localStorage.setItem('resource-manager.theme', 'light')
    initTheme()
    expect(useThemeStore.getState().override).toBe('light')
    expect(root.classList.contains('dark')).toBe(false)
  })

  it('keeps the tab usable when localStorage is denied', () => {
    vi.stubGlobal('localStorage', {
      getItem: () => {
        throw new Error('blocked')
      },
      setItem: () => {
        throw new Error('blocked')
      },
    })
    initTheme()
    expect(useThemeStore.getState().override).toBeNull()
    useThemeStore.getState().setTheme('dark')
    expect(useThemeStore.getState().override).toBe('dark')
  })

  it('applies the system theme before the first render', async () => {
    installMatchMedia({ [DARK_QUERY]: true })
    initTheme()
    expect(root.classList.contains('dark')).toBe(true)
    await nextFrame()
  })
})
