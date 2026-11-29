import { fireEvent, render, screen } from '@testing-library/react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import { DARK_QUERY } from '@/shared/lib/media'
import { useThemeStore } from '@/shared/lib/theme'
import { installMatchMedia } from '@/shared/testing/match-media'

import { App } from './App'

const root = document.documentElement

beforeEach(() => {
  root.classList.remove('dark', 'theme-switching')
  delete root.dataset.appMounted
  useThemeStore.setState({ override: null })
})

afterEach(() => {
  vi.unstubAllGlobals()
})

describe('App shell', () => {
  it('renders the header wordmark and the theme toggle', () => {
    installMatchMedia({ [DARK_QUERY]: false })
    render(<App />)

    expect(screen.getByRole('banner').textContent).toContain('Resource Manager')
    expect(screen.getByRole('button', { name: 'Switch to dark theme' })).toBeTruthy()
  })

  it('flips .dark on <html> and the toggle label when the toggle is pressed', () => {
    installMatchMedia({ [DARK_QUERY]: false })
    render(<App />)
    expect(root.classList.contains('dark')).toBe(false)

    fireEvent.click(screen.getByRole('button', { name: 'Switch to dark theme' }))
    expect(root.classList.contains('dark')).toBe(true)

    fireEvent.click(screen.getByRole('button', { name: 'Switch to light theme' }))
    expect(root.classList.contains('dark')).toBe(false)
    expect(screen.getByRole('button', { name: 'Switch to dark theme' })).toBeTruthy()
  })

  it('starts dark when the system prefers dark', () => {
    installMatchMedia({ [DARK_QUERY]: true })
    render(<App />)

    expect(root.classList.contains('dark')).toBe(true)
    expect(screen.getByRole('button', { name: 'Switch to light theme' })).toBeTruthy()
  })

  it('signals that the app mounted', () => {
    installMatchMedia({})
    const onMounted = vi.fn()
    window.addEventListener('app:mounted', onMounted)

    render(<App />)

    expect(root.dataset.appMounted).toBe('true')
    expect(onMounted).toHaveBeenCalled()
    window.removeEventListener('app:mounted', onMounted)
  })
})
