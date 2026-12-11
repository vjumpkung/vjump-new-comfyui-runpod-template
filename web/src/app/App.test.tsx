import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import { useLogStore } from '@/features/runtime/log-buffer'
import { initLocale } from '@/shared/i18n/locale'
import { DARK_QUERY } from '@/shared/lib/media'
import { useThemeStore } from '@/shared/lib/theme'
import type { SystemInfo } from '@/shared/api/contracts/SystemInfo'
import { installMatchMedia } from '@/shared/testing/match-media'

import { App } from './App'
import { createManagerState, useConnection } from './manager-state'

// Terminal rendering and measurement require a real browser.
vi.mock('@/features/runtime/log-terminal', () => ({ LogTerminal: () => null }))

const root = document.documentElement
const runtime = { state: 'running', since_ms: 1 }
const system: SystemInfo = {
  platform: 'vast',
  gpus: [],
  gpu_reason: 'no_gpu',
  torch: { state: 'ok', cuda_available: false, torch_version: '2.0' },
  disks: [{ mount: '/', free: 1024, total: 2048 }],
  versions: { manager: '0.1.0', commit: 'abcd', image_tag: 'edge', comfyui_commit: 'ef01' },
  secure_hint: 'http',
}
const services = [
  { service: 'comfyui', label: 'ComfyUI', port: 8188, kind: 'same_host' },
  {
    service: 'tunnel',
    label: 'Tunnel',
    port: 8888,
    kind: 'absolute',
    url: 'https://test.trycloudflare.com/',
  },
]

function mockServer(runtimeState = runtime, systemInfo = system, serviceLinks = services) {
  const request = vi.fn((path: string, init?: RequestInit) => {
    const url = new URL(path, window.location.origin)
    if (url.pathname === '/api/v1/system') return Promise.resolve(Response.json(systemInfo))
    if (url.pathname === '/api/v1/links') return Promise.resolve(Response.json(serviceLinks))
    if (url.pathname === '/api/v1/runtime') return Promise.resolve(Response.json(runtimeState))
    if (url.pathname === '/api/v1/nodes/jobs') return Promise.resolve(Response.json([]))
    if (url.pathname === '/api/v1/outputs')
      return Promise.resolve(Response.json({ page: 1, total_pages: 0, items: [] }))
    if (url.pathname === '/api/v1/logs')
      return Promise.resolve(Response.json({ lines: [], first_seq: 1, next_seq: 1 }))
    if (init?.method === 'POST')
      return Promise.resolve(Response.json({ state: 'stopping', since_ms: 2 }, { status: 202 }))
    return Promise.resolve(new Response(null, { status: 404 }))
  })
  vi.stubGlobal('fetch', request)
  return request
}

function renderApp() {
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false, gcTime: Infinity } },
  })
  const manager = createManagerState(client)
  const view = render(
    <QueryClientProvider client={client}>
      <App manager={manager} />
    </QueryClientProvider>,
  )
  return { ...view, manager }
}

function navigate(name: string) {
  const link = screen.getAllByRole<HTMLAnchorElement>('link', { name })[0]
  window.history.pushState(null, '', link.hash)
  fireEvent(window, new Event('hashchange'))
}

beforeEach(() => {
  root.classList.remove('dark', 'theme-switching')
  delete root.dataset.appMounted
  window.localStorage.clear()
  window.history.replaceState(null, '', '/')
  initLocale()
  useThemeStore.setState({ override: null })
  useConnection.setState({ status: 'connecting', authEnabled: undefined })
  useLogStore.getState().reset()
  installMatchMedia({ [DARK_QUERY]: false })
  mockServer()
})

afterEach(() => vi.restoreAllMocks())

describe('manager shell', () => {
  it('mounts with all six pages and exposes a native outputs download', async () => {
    const onMounted = vi.fn()
    window.addEventListener('app:mounted', onMounted, { once: true })
    renderApp()
    expect(root.dataset.appMounted).toBe('true')
    expect(onMounted).toHaveBeenCalledOnce()
    expect(screen.getByRole('banner').textContent).toContain('Resource Manager')
    await screen.findByText('No GPU reported.')
    navigate('Models')
    expect(screen.getByRole('heading', { name: 'Packs' })).toBeTruthy()
    navigate('Custom nodes')
    expect(screen.getByRole('heading', { name: 'Custom nodes' })).toBeTruthy()
    expect(await screen.findByText('No custom node installs yet.')).toBeTruthy()
    navigate('Outputs')
    expect(screen.getByRole('heading', { name: 'Outputs' })).toBeTruthy()
    const zip = screen.getByRole('link', { name: 'Download all outputs (.zip)' })
    expect(zip.getAttribute('href')).toBe('/api/v1/outputs/zip')
    expect(zip.hasAttribute('download')).toBe(true)
    expect(await screen.findByText('No output files yet.')).toBeTruthy()
  })

  it('starts on a linked page and persists the Thai locale', async () => {
    window.history.replaceState(null, '', '/#/settings')
    const app = renderApp()
    expect(screen.getByRole('heading', { name: 'Settings', level: 1 })).toBeTruthy()
    fireEvent.click(screen.getByRole('radio', { name: 'ไทย' }))
    expect(await screen.findByRole('heading', { name: 'การตั้งค่า', level: 1 })).toBeTruthy()
    expect(root.lang).toBe('th')
    expect(localStorage.getItem('resource-manager.locale')).toBe('th')
    app.unmount()
    initLocale()
    renderApp()
    expect(screen.getByRole('heading', { name: 'การตั้งค่า', level: 1 })).toBeTruthy()
    expect(window.location.hash).toBe('#/settings')
  })

  it('previews a video by URL and deletes it only after confirmation', async () => {
    const request = mockServer()
    const file = {
      path: 'runs/clip #1.mp4',
      name: 'clip #1.mp4',
      size: 300,
      mtime_ms: 1,
      kind: 'video',
    }
    let removed = false
    const server = vi.fn((path: string, init?: RequestInit) => {
      if (path === '/api/v1/outputs?page=1') {
        return Promise.resolve(
          Response.json({ page: 1, total_pages: 1, items: removed ? [] : [file] }),
        )
      }
      if (path === '/api/v1/outputs?path=runs%2Fclip+%231.mp4' && init?.method === 'DELETE') {
        removed = true
        return Promise.resolve(new Response(null, { status: 204 }))
      }
      return request(path, init)
    })
    vi.stubGlobal('fetch', server)
    renderApp()
    navigate('Outputs')
    fireEvent.click(await screen.findByRole('button', { name: file.name }))
    const preview = await screen.findByRole('dialog', { name: file.path })
    const video = preview.querySelector('video')
    expect(video?.controls).toBe(true)
    const download = within(preview).getByRole<HTMLAnchorElement>('link', { name: 'Download' })
    expect(download.download).toBe(file.name)
    expect(download.getAttribute('href')).toBe(video?.getAttribute('src'))
    fireEvent.click(within(preview).getByRole('button', { name: 'Close' }))
    fireEvent.click(screen.getByRole('button', { name: `Delete ${file.name}` }))
    const confirmation = await screen.findByRole('alertdialog', { name: `Delete ${file.path}?` })
    expect(removed).toBe(false)
    fireEvent.click(within(confirmation).getByRole('button', { name: 'Delete' }))
    expect(await screen.findByText('No output files yet.')).toBeTruthy()
    expect(removed).toBe(true)
  })

  it('renders system data, the VastAI warning, and safe native links', async () => {
    useConnection.setState({ status: 'connected', authEnabled: false })
    renderApp()
    expect(await screen.findByText('No CUDA detected — recreate the pod')).toBeTruthy()
    expect(screen.getByText(/Anyone who can reach this VastAI instance/)).toBeTruthy()
    expect(screen.getByText('1 KiB free of 2 KiB')).toBeTruthy()
    const comfy = await within(screen.getByRole('main')).findByRole('link', {
      name: 'Open ComfyUI',
    })
    expect(new URL(comfy.getAttribute('href')!).port).toBe('8188')
    expect(comfy.getAttribute('target')).toBe('_blank')
    expect(comfy.getAttribute('rel')).toBe('noopener')
    expect(screen.getByRole('link', { name: 'Tunnel · 8888' }).getAttribute('href')).toBe(
      'https://test.trycloudflare.com/',
    )
  })

  it('shows CPU, RAM, GPU utilization and VRAM meters', async () => {
    const gpu = {
      index: 0,
      name: 'RTX 4090',
      vram_total: 4096,
      vram_used: 1024,
      utilization: 37,
      driver: '590.0',
    }
    mockServer(runtime, {
      ...system,
      cpu_percent: 0,
      memory: { used: 1024, total: 2048 },
      gpus: [gpu],
    })
    renderApp()
    const meters = [
      ['CPU', 0, 100, '0%'],
      ['RAM', 1024, 2048, '1 KiB / 2 KiB'],
      ['RTX 4090 GPU', 37, 100, '37%'],
      ['RTX 4090 VRAM', 1024, 4096, '1 KiB / 4 KiB'],
    ] as const
    for (const [name, value, max, text] of meters) {
      const meter = await screen.findByRole<HTMLProgressElement>('progressbar', { name })
      expect([meter.value, meter.max]).toEqual([value, max])
      expect(meter.parentElement?.textContent).toContain(text)
    }
  })

  it('omits the meters the server does not report', async () => {
    mockServer(runtime, {
      ...system,
      gpus: [{ index: 0, name: 'RTX 4090', vram_total: 4096, vram_used: 1024, driver: '590.0' }],
    })
    renderApp()
    await screen.findByRole('progressbar', { name: 'RTX 4090 VRAM' })
    expect(screen.getAllByRole('progressbar')).toHaveLength(1)
  })

  it('opens the RunPod proxy from the header only while ComfyUI is ready', async () => {
    window.history.replaceState(null, '', '/#/outputs')
    const proxy = 'https://pod-123-8188.proxy.runpod.net/'
    mockServer({ state: 'starting', since_ms: 1 }, { ...system, platform: 'runpod' }, [
      { ...services[0], kind: 'absolute', url: proxy },
    ])
    const { manager } = renderApp()
    const header = within(screen.getByRole('banner'))
    await header.findByText('Starting')
    const shortcut = header.getByRole('link', { name: 'Open ComfyUI' })
    expect(shortcut.getAttribute('aria-disabled')).toBe('true')
    expect(shortcut.hasAttribute('href')).toBe(false)

    act(() => {
      manager.onFrame({ type: 'runtime.status', seq: 2, data: { state: 'running', since_ms: 2 } })
    })
    await waitFor(() => expect(shortcut.getAttribute('href')).toBe(proxy))
    expect(shortcut.getAttribute('target')).toBe('_blank')
    act(() => {
      manager.onFrame({ type: 'runtime.status', seq: 3, data: { state: 'stopping', since_ms: 3 } })
    })
    await waitFor(() => expect(shortcut.hasAttribute('href')).toBe(false))
  })

  it('opens the VastAI public IP link and ignores tunnel updates', async () => {
    const direct = 'http://203.0.113.3:28188/'
    mockServer(runtime, system, [{ ...services[0], kind: 'absolute', url: direct }, services[1]])
    const { manager } = renderApp()
    const header = within(screen.getByRole('banner'))
    await header.findByText('Running')
    const shortcut = header.getByRole('link', { name: 'Open ComfyUI' })
    await waitFor(() => expect(shortcut.getAttribute('href')).toBe(direct))
    const url = 'https://comfy.trycloudflare.com/'
    act(() => {
      manager.onFrame({ type: 'tunnel.updated', seq: 2, data: { port: 8188, state: 'up', url } })
    })
    expect(shortcut.getAttribute('href')).toBe(direct)
  })

  it('falls back to the VastAI ComfyUI tunnel only while it is available', async () => {
    const { manager } = renderApp()
    const header = within(screen.getByRole('banner'))
    await header.findByText('Running')
    const shortcut = header.getByRole('link', { name: 'Open ComfyUI' })
    expect(shortcut.hasAttribute('href')).toBe(false)
    const url = 'https://comfy.trycloudflare.com/'
    act(() => {
      manager.onFrame({ type: 'tunnel.updated', seq: 2, data: { port: 8188, state: 'up', url } })
    })
    await waitFor(() => expect(shortcut.getAttribute('href')).toBe(url))
    act(() => {
      manager.onFrame({ type: 'tunnel.updated', seq: 3, data: { port: 8188, state: 'down' } })
    })
    await waitFor(() => expect(shortcut.hasAttribute('href')).toBe(false))
  })

  it('shows a selectable manual copy dialog and dismisses it with Escape', async () => {
    vi.stubGlobal('isSecureContext', false)
    renderApp()
    const button = await screen.findByRole('button', { name: 'Copy link for Tunnel · 8888' })
    fireEvent.click(button)
    const dialog = await screen.findByRole('dialog')
    expect(within(dialog).getByRole<HTMLTextAreaElement>('textbox').value).toBe(
      'https://test.trycloudflare.com/',
    )
    fireEvent.keyDown(dialog, { key: 'Escape' })
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())
  })

  it('confirms a runtime action and shows a native download for an empty log', async () => {
    const request = mockServer()
    renderApp()
    navigate('ComfyUI')
    expect(await screen.findByText('Waiting for log lines.')).toBeTruthy()
    expect(screen.getByRole('link', { name: 'Download log' }).getAttribute('href')).toBe(
      '/api/v1/logs/download',
    )
    const stop = await screen.findByRole('button', { name: 'Stop' })
    fireEvent.click(stop)
    const dialog = await screen.findByRole('alertdialog', { name: 'Stop ComfyUI?' })
    expect(request.mock.calls.some(([, init]) => init?.method === 'POST')).toBe(false)
    fireEvent.click(within(dialog).getByRole('button', { name: 'Stop' }))
    await waitFor(() =>
      expect(request).toHaveBeenCalledWith(
        '/api/v1/runtime/stop',
        expect.objectContaining({ method: 'POST' }),
      ),
    )
    expect(await screen.findByText('ComfyUI stop requested.')).toBeTruthy()
  })

  it('shows a retry when the log snapshot fails', async () => {
    let ok = false
    const request = mockServer()
    vi.stubGlobal('fetch', (path: string, init?: RequestInit) =>
      path.startsWith('/api/v1/logs') && !ok
        ? Promise.resolve(new Response(null, { status: 503 }))
        : request(path, init),
    )
    renderApp()
    navigate('ComfyUI')
    expect(await screen.findByText(/Could not load the program log/)).toBeTruthy()
    ok = true
    fireEvent.click(screen.getByRole('button', { name: 'Retry' }))
    expect(await screen.findByText('Waiting for log lines.')).toBeTruthy()
  })

  it('finds log lines regardless of case and navigates between matches', async () => {
    renderApp()
    navigate('ComfyUI')
    await screen.findByText('Waiting for log lines.')
    act(() =>
      useLogStore.getState().append([
        { seq: 1, ts_ms: 1, text: 'First ER\x1b[31mROR\x1b[0m', replace_last: false },
        { seq: 2, ts_ms: 2, text: 'Other line', replace_last: false },
        { seq: 3, ts_ms: 3, text: 'Next error', replace_last: false },
      ]),
    )
    const search = screen.getByRole('searchbox', { name: 'Search logs' })
    fireEvent.change(search, { target: { value: 'eRrOr' } })
    expect(screen.getByText('Matches: 2')).toBeTruthy()
    fireEvent.click(screen.getByRole('button', { name: 'Show matching lines only' }))
    fireEvent.keyDown(search, { key: 'Enter' })
    expect(screen.getByText('Match 1 of 2')).toBeTruthy()
    fireEvent.click(screen.getByRole('button', { name: 'Previous match' }))
    expect(screen.getByText('Match 2 of 2')).toBeTruthy()
  })

  it('persists the theme toggle and lets Settings return to the system preference', async () => {
    renderApp()
    const toggle = screen.getByRole('button', { name: 'Switch to dark theme' })
    fireEvent.click(toggle)
    expect(root.classList.contains('dark')).toBe(true)
    expect(window.localStorage.getItem('resource-manager.theme')).toBe('dark')
    navigate('Settings')
    expect(await screen.findByText('Manager version')).toBeTruthy()
    expect(screen.getByRole('link', { name: 'Documentation' }).getAttribute('href')).toBe(
      'https://vjump.dev/blog/tutorial/comfyui-runpod-resource-manager-en',
    )
    fireEvent.click(screen.getByRole('radio', { name: 'System' }))
    expect(root.classList.contains('dark')).toBe(false)
    expect(window.localStorage.getItem('resource-manager.theme')).toBeNull()
  })
})
