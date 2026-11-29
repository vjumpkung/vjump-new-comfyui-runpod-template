import { act, renderHook } from '@testing-library/react'
import { afterEach, describe, expect, it, vi } from 'vitest'

import { installMatchMedia } from '@/shared/testing/match-media'

import {
  DARK_QUERY,
  REDUCED_MOTION_QUERY,
  matchesMedia,
  usePageVisible,
  usePrefersDark,
  usePrefersReducedMotion,
} from './media'

afterEach(() => {
  vi.unstubAllGlobals()
})

describe('matchesMedia', () => {
  it('reports the current match of a query', () => {
    installMatchMedia({ [DARK_QUERY]: true })
    expect(matchesMedia(DARK_QUERY)).toBe(true)
    expect(matchesMedia(REDUCED_MOTION_QUERY)).toBe(false)
  })

  it('is false when matchMedia is unavailable', () => {
    vi.stubGlobal('matchMedia', undefined)
    expect(matchesMedia(DARK_QUERY)).toBe(false)
  })
})

describe('usePrefersDark', () => {
  it('starts from the current value and follows changes', () => {
    const media = installMatchMedia({ [DARK_QUERY]: false })
    const { result } = renderHook(() => usePrefersDark())
    expect(result.current).toBe(false)

    act(() => media.set(DARK_QUERY, true))
    expect(result.current).toBe(true)
  })

  it('stops listening when unmounted', () => {
    const media = installMatchMedia({ [DARK_QUERY]: false })
    const { result, unmount } = renderHook(() => usePrefersDark())
    unmount()
    act(() => media.set(DARK_QUERY, true))
    expect(result.current).toBe(false)
  })

  it('is false when matchMedia is unavailable', () => {
    vi.stubGlobal('matchMedia', undefined)
    const { result } = renderHook(() => usePrefersDark())
    expect(result.current).toBe(false)
  })
})

describe('usePrefersReducedMotion', () => {
  it('follows the reduced-motion query', () => {
    const media = installMatchMedia({ [REDUCED_MOTION_QUERY]: true })
    const { result } = renderHook(() => usePrefersReducedMotion())
    expect(result.current).toBe(true)

    act(() => media.set(REDUCED_MOTION_QUERY, false))
    expect(result.current).toBe(false)
  })
})

describe('usePageVisible', () => {
  it('follows visibilitychange', () => {
    const state = vi.spyOn(document, 'visibilityState', 'get')
    state.mockReturnValue('visible')
    const { result } = renderHook(() => usePageVisible())
    expect(result.current).toBe(true)

    state.mockReturnValue('hidden')
    act(() => {
      document.dispatchEvent(new Event('visibilitychange'))
    })
    expect(result.current).toBe(false)
    state.mockRestore()
  })
})
