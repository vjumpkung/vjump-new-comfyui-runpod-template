import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import { useLogStore } from '@/features/runtime/log-buffer'
import { DARK_QUERY } from '@/shared/lib/media'
import { useThemeStore } from '@/shared/lib/theme'
import { installMatchMedia } from '@/shared/testing/match-media'

import { App } from './App'
import { createManagerState, useConnection } from './manager-state'

const root = document.documentElement
const runtime = { state: 'running', since_ms: 1 }
const system = {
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

function mockServer(runtimeState = runtime) {
  const request = vi.fn((path: string, init?: RequestInit) => {
    const url = new URL(path, window.location.origin)
    if (url.pathname === '/api/v1/system') return Promise.resolve(Response.json(system))
    if (url.pathname === '/api/v1/links') return Promise.resolve(Response.json(services))
    if (url.pathname === '/api/v1/runtime') return Promise.resolve(Response.json(runtimeState))
    if (url.pathname === '/api/v1/nodes/jobs') return Promise.resolve(Response.json([]))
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
  return render(
    <QueryClientProvider client={client}>
      <App manager={manager} />
    </QueryClientProvider>,
  )
}

function navigate(name: string) {
  fireEvent.click(screen.getAllByRole('button', { name })[0])
}

beforeEach(() => {
  root.classList.remove('dark', 'theme-switching')
  delete root.dataset.appMounted
  window.localStorage.clear()
  useThemeStore.setState({ override: null })
  useConnection.setState({ status: 'connecting', authEnabled: undefined })
  useLogStore.getState().reset()
  installMatchMedia({ [DARK_QUERY]: false })
  mockServer()
})

afterEach(() => vi.restoreAllMocks())

describe('PH2 shell', () => {
  it('mounts with all six pages and labels the Outputs placeholder', async () => {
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
    expect(screen.queryByText('This page is a placeholder.')).toBeNull()
    navigate('Outputs')
    expect(screen.getByRole('heading', { name: 'Outputs' })).toBeTruthy()
    expect(screen.getByText('This page is a placeholder.')).toBeTruthy()
  })

  it('renders system data, the VastAI warning, and safe native links', async () => {
    useConnection.setState({ status: 'connected', authEnabled: false })
    renderApp()
    expect(await screen.findByText('No CUDA detected — recreate the pod')).toBeTruthy()
    expect(screen.getByText(/Anyone who can reach this VastAI instance/)).toBeTruthy()
    expect(screen.getByText('1 KiB free of 2 KiB')).toBeTruthy()
    const comfy = await screen.findByRole('link', { name: 'Open ComfyUI' })
    expect(new URL(comfy.getAttribute('href')!).port).toBe('8188')
    expect(comfy.getAttribute('target')).toBe('_blank')
    expect(comfy.getAttribute('rel')).toBe('noopener')
    expect(screen.getByRole('link', { name: 'Tunnel · 8888' }).getAttribute('href')).toBe(
      'https://test.trycloudflare.com/',
    )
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

  it('persists the theme toggle and lets Settings return to the system preference', async () => {
    renderApp()
    const toggle = screen.getByRole('button', { name: 'Switch to dark theme' })
    fireEvent.click(toggle)
    expect(root.classList.contains('dark')).toBe(true)
    expect(window.localStorage.getItem('resource-manager.theme')).toBe('dark')
    navigate('Settings')
    expect(await screen.findByText('Manager version')).toBeTruthy()
    expect(screen.getByRole('link', { name: 'Thai RunPod tutorial' })).toBeTruthy()
    fireEvent.click(screen.getByRole('radio', { name: 'System' }))
    expect(root.classList.contains('dark')).toBe(false)
    expect(window.localStorage.getItem('resource-manager.theme')).toBeNull()
  })
})
