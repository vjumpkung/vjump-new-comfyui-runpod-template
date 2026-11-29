// FR-FE-BOOT-2: public/boot.js is a plain classic script, so the test runs its source in the
// jsdom page and drives the failure paths.
import { readFileSync } from 'node:fs'
import { runInThisContext } from 'node:vm'
import { resolve } from 'node:path'

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import { installMatchMedia } from '@/shared/testing/match-media'

const bootSource = readFileSync(resolve(import.meta.dirname, '../../public/boot.js'), 'utf8')
const root = document.documentElement

function runBoot(): void {
  runInThisContext(bootSource)
}

function stubHealth(result: 'ok' | 'down') {
  vi.stubGlobal(
    'fetch',
    vi.fn(() =>
      result === 'ok'
        ? Promise.resolve(new Response('{}', { status: 200 }))
        : Promise.reject(new TypeError('Failed to fetch')),
    ),
  )
}

function failScript(): void {
  const script = document.createElement('script')
  document.body.appendChild(script)
  script.dispatchEvent(new Event('error'))
}

function panel(): HTMLElement | null {
  return document.querySelector<HTMLElement>('[data-boot-panel]')
}

beforeEach(() => {
  vi.useFakeTimers()
  document.body.innerHTML = '<div id="root"><p>Loading</p></div>'
  root.classList.remove('dark')
  root.removeAttribute('data-app-mounted')
  window.localStorage.clear()
  installMatchMedia({})
})

afterEach(() => {
  // Detaches boot.js listeners and timers left by the test.
  window.dispatchEvent(new Event('app:mounted'))
  vi.useRealTimers()
  vi.unstubAllGlobals()
})

describe('boot.js', () => {
  it('sets the first-paint dark theme from the system preference', () => {
    installMatchMedia({ '(prefers-color-scheme: dark)': true })
    runBoot()
    expect(root.classList.contains('dark')).toBe(true)
  })

  it('leaves the theme light when the system prefers light', () => {
    runBoot()
    expect(root.classList.contains('dark')).toBe(false)
  })

  it('applies the saved override before the app loads', () => {
    window.localStorage.setItem('resource-manager.theme', 'dark')
    runBoot()
    expect(root.classList.contains('dark')).toBe(true)
  })

  it('shows the bundle panel when a script fails and the server answers', async () => {
    stubHealth('ok')
    runBoot()
    failScript()
    await vi.advanceTimersByTimeAsync(0)

    expect(panel()?.dataset.bootPanel).toBe('bundle')
    expect(panel()?.textContent).toContain('The app failed to load')
  })

  it('shows the bundle panel for a script parse error', async () => {
    stubHealth('ok')
    runBoot()
    window.dispatchEvent(new ErrorEvent('error', { error: new SyntaxError('bad') }))
    await vi.advanceTimersByTimeAsync(0)

    expect(panel()?.dataset.bootPanel).toBe('bundle')
  })

  it('ignores runtime errors that are not script failures', async () => {
    stubHealth('ok')
    runBoot()
    window.dispatchEvent(new ErrorEvent('error', { error: new TypeError('boom') }))
    await vi.advanceTimersByTimeAsync(0)

    expect(panel()).toBeNull()
  })

  it('shows the server-unreachable panel when the health probe fails', async () => {
    stubHealth('down')
    runBoot()
    failScript()
    await vi.advanceTimersByTimeAsync(0)

    expect(panel()?.dataset.bootPanel).toBe('unreachable')
    expect(panel()?.textContent).toContain('Server unreachable')
  })

  it('shows the did-not-start panel after the mount timeout when the server answers', async () => {
    stubHealth('ok')
    runBoot()
    await vi.advanceTimersByTimeAsync(9999)
    expect(panel()).toBeNull()

    await vi.advanceTimersByTimeAsync(1)
    expect(panel()?.dataset.bootPanel).toBe('timeout')
  })

  it('links to ComfyUI, JupyterLab and /safe by replacing the port of the page', async () => {
    stubHealth('down')
    runBoot()
    failScript()
    await vi.advanceTimersByTimeAsync(0)

    const hrefs = [...document.querySelectorAll<HTMLAnchorElement>('[data-boot-panel] a')].map(
      (link) => [link.textContent, link.getAttribute('href')],
    )
    const page = new URL(window.location.href)
    const withPort = (port: number) => `${page.protocol}//${page.hostname}:${port}/`
    expect(hrefs).toEqual([
      ['ComfyUI', withPort(8188)],
      ['JupyterLab', withPort(8888)],
      ['Safe page', '/safe'],
    ])
  })

  it('does nothing once the app has mounted, and leaves no timer running', async () => {
    stubHealth('down')
    runBoot()
    root.setAttribute('data-app-mounted', 'true')
    window.dispatchEvent(new Event('app:mounted'))

    expect(vi.getTimerCount()).toBe(0)
    failScript()
    await vi.advanceTimersByTimeAsync(20000)
    expect(panel()).toBeNull()
  })
})
