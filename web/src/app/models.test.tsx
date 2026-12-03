import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import { useTokenPrompts } from '@/features/models/token-prompts'
import type { DownloadJob } from '@/shared/api/contracts/DownloadJob'
import * as browserFiles from '@/shared/lib/browser-files'
import { installMatchMedia } from '@/shared/testing/match-media'

import { App } from './App'
import { createManagerState, useConnection } from './manager-state'

const pack = { id: 'starter', name: 'Starter models', url: 'https://example.test/list.json' }
const resource = { name: 'Example encoder', type: 'clip', url: 'https://example.test/encoder' }
const modelUrl = 'http://hf.co/owner/model/resolve/main/file.safetensors'
const job: DownloadJob = {
  id: 'job-1',
  name: 'Example model',
  url_redacted: modelUrl,
  category: 'unet',
  provider: 'huggingface',
  engine: 'hf',
  state: 'paused',
  bytes_done: 0,
  estimated: false,
  verified: null,
  created_ms: 1,
  updated_ms: 1,
  attempts: 0,
}
const system = {
  platform: 'local',
  gpus: [],
  torch: { state: 'pending' },
  disks: [
    { mount: '/', free: 1024, total: 2048 },
    { mount: '/notebooks/my-runpod-volume', free: 4096, total: 8192 },
  ],
  versions: { manager: '1', commit: 'sha' },
  secure_hint: 'http',
}

type Route = (init?: RequestInit) => Response
const ok = () => new Response(null, { status: 204 })
const error = (status: number, code: string, details?: object) =>
  Response.json({ error: { code, message: code, details } }, { status })

function setup(routes: Record<string, Route> = {}) {
  const catalog = {
    source: 'bundled',
    fetched_at_ms: 0,
    warnings: 0,
    categories: [
      { name: 'Foundation', packs: [pack] },
      { name: 'Add-ons', packs: [] },
    ],
  }
  const handlers: Record<string, Route> = {
    'GET /api/v1/system': () => Response.json(system),
    'GET /api/v1/runtime': () => Response.json({ state: 'stopped', since_ms: 1 }),
    'GET /api/v1/links': () => Response.json([]),
    'GET /api/v1/catalog': () => Response.json(catalog),
    'POST /api/v1/catalog/refresh': () => Response.json(catalog),
    'GET /api/v1/catalog/packs/starter': () =>
      Response.json({ pack, items: [resource], invalid: [] }),
    'GET /api/v1/categories': () =>
      Response.json([
        { name: 'extra', dir: 'extra', common: false },
        { name: 'unet', dir: 'unet', common: true },
      ]),
    'GET /api/v1/downloads': () => Response.json([]),
    'GET /api/v1/library?category=extra': () => Response.json([]),
    ...routes,
  }
  const fetcher = vi.fn((path: string, init?: RequestInit) => {
    const handler = handlers[`${init?.method ?? 'GET'} ${path}`]
    return Promise.resolve(handler?.(init) ?? new Response(null, { status: 404 }))
  })
  vi.stubGlobal('fetch', fetcher)
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false, gcTime: Infinity } },
  })
  const manager = createManagerState(client)
  render(
    <QueryClientProvider client={client}>
      <App manager={manager} />
    </QueryClientProvider>,
  )
  return { manager, fetcher }
}

function navigate(name: string) {
  const link = screen.getAllByRole<HTMLAnchorElement>('link', { name })[0]
  window.history.pushState(null, '', link.hash)
  fireEvent(window, new Event('hashchange'))
}

async function enterDownload() {
  const textbox = await screen.findByRole('textbox', { name: 'Model URL' })
  fireEvent.change(textbox, { target: { value: modelUrl } })
  expect(screen.getByText('Plain HTTP is unencrypted.')).toBeTruthy()
  const category = screen.getByRole<HTMLInputElement>('combobox', { name: 'Category' })
  await waitFor(() => expect(category.disabled).toBe(false))
  fireEvent.keyDown(category, { key: 'ArrowDown' })
  const popup = within(await screen.findByRole('listbox'))
  expect(popup.getAllByRole('option').map((option) => option.textContent)).toEqual([
    'unet',
    'extra',
  ])
  fireEvent.change(category, { target: { value: 'une' } })
  const options = await popup.findAllByRole('option')
  expect(options.map((option) => option.textContent)).toEqual(['unet'])
  fireEvent.click(options[0])
  fireEvent.click(screen.getByRole('button', { name: 'Queue download' }))
}

beforeEach(() => {
  window.history.replaceState(null, '', '/')
  useTokenPrompts.setState({ prompts: [] })
  useConnection.setState({ status: 'connecting', authEnabled: undefined })
  installMatchMedia({})
})
afterEach(() => vi.restoreAllMocks())

describe('PH3 browser flows', () => {
  it('queues packs in catalog order and sends preview exclusions', async () => {
    const queued = vi.fn(() =>
      Response.json({ created: 0, skipped: 1, results: [] }, { status: 202 }),
    )
    const { fetcher } = setup({ 'POST /api/v1/downloads/packs': queued })
    navigate('Models')
    expect(await screen.findByText('Catalog source · Bundled')).toBeTruthy()
    expect(
      screen.getAllByRole('heading', { level: 3 }).map((heading) => heading.textContent),
    ).toEqual(['Foundation', 'Add-ons'])
    expect(fetcher.mock.calls.some(([path]) => path.includes('/catalog/packs/'))).toBe(false)
    fireEvent.click(screen.getByRole('button', { name: 'Refresh catalog' }))
    await waitFor(() =>
      expect(fetcher).toHaveBeenCalledWith(
        '/api/v1/catalog/refresh',
        expect.objectContaining({ method: 'POST' }),
      ),
    )
    const packCheckbox = screen.getByRole('checkbox', { name: pack.name })
    fireEvent.click(packCheckbox)
    fireEvent.click(screen.getByRole('button', { name: `Preview ${pack.name}` }))
    fireEvent.click(await screen.findByRole('checkbox', { name: /Example encoder/ }))
    fireEvent.click(screen.getByRole('button', { name: 'Download selected' }))
    await waitFor(() =>
      expect(queued).toHaveBeenCalledWith(
        expect.objectContaining({
          body: JSON.stringify({ pack_ids: [pack.id], exclude_urls: [resource.url] }),
        }),
      ),
    )
    await waitFor(() => expect(packCheckbox.getAttribute('aria-checked')).toBe('false'))
  })

  it('scrolls to the queue after a custom URL is queued', async () => {
    const scrollIntoView = vi.fn()
    Object.defineProperty(Element.prototype, 'scrollIntoView', {
      configurable: true,
      writable: true,
      value: scrollIntoView,
    })
    try {
      setup({ 'POST /api/v1/downloads': () => Response.json({ result: 'queued' }) })
      navigate('Models')
      await enterDownload()
      const queue = document.getElementById('download-queue')
      expect(queue).not.toBeNull()
      // Base UI also scrolls highlighted options into view, so look for the queue among the calls.
      await waitFor(() => expect(scrollIntoView.mock.contexts).toContain(queue))
      expect(scrollIntoView.mock.calls[scrollIntoView.mock.contexts.indexOf(queue)]).toEqual([
        { behavior: 'smooth', block: 'start' },
      ])
    } finally {
      Reflect.deleteProperty(Element.prototype, 'scrollIntoView')
    }
  })

  it('reposts a custom request with the selected conflict policy and displays the server outcome', async () => {
    const post = vi
      .fn()
      .mockReturnValueOnce(
        error(409, 'name_conflict', { choices: ['overwrite', 'keep_both', 'skip'] }),
      )
      .mockReturnValueOnce(Response.json({ result: 'already_downloaded' }))
    setup({ 'POST /api/v1/downloads': post as Route })
    navigate('Models')
    await enterDownload()
    const dialog = await screen.findByRole('dialog', { name: 'File name conflict' })
    expect(within(dialog).getByRole('button', { name: 'Overwrite' })).toBeTruthy()
    expect(within(dialog).getByRole('button', { name: 'Skip' })).toBeTruthy()
    fireEvent.click(within(dialog).getByRole('button', { name: 'Keep both' }))
    await waitFor(() =>
      expect(post).toHaveBeenLastCalledWith(
        expect.objectContaining({
          body: JSON.stringify({ url: modelUrl, category: 'unet', on_conflict: 'keep_both' }),
        }),
      ),
    )
    expect(await screen.findByText('already_downloaded')).toBeTruthy()
  })

  it('deduplicates REST and WebSocket token prompts and retries after the credential write', async () => {
    const { manager, fetcher } = setup({
      'POST /api/v1/downloads': () =>
        error(422, 'token_required', {
          provider: 'huggingface',
          reason: 'rejected',
          job_id: job.id,
        }),
      'PUT /api/v1/settings/credentials/huggingface': ok,
      'POST /api/v1/downloads/job-1/retry': () => Response.json(job),
    })
    navigate('Models')
    await enterDownload()
    const dialog = await screen.findByRole('dialog', { name: 'Hugging Face token required' })
    act(() =>
      manager.onFrame({
        type: 'token.required',
        seq: 2,
        data: {
          provider: 'huggingface',
          reason: 'rejected',
          job_id: job.id,
          name: job.name,
          category: job.category,
          url_redacted: job.url_redacted,
        },
      }),
    )
    expect(within(dialog).getByRole('link').getAttribute('href')).toBe(
      'https://huggingface.co/settings/tokens',
    )
    const password = within(dialog).getByLabelText<HTMLInputElement>('Hugging Face token')
    expect(password.type).toBe('password')
    fireEvent.change(password, { target: { value: 'test-canary-token' } })
    fireEvent.click(within(dialog).getByRole('button', { name: 'Save & retry' }))
    await waitFor(() => {
      const writes = fetcher.mock.calls.filter(
        ([, init]) => init?.method === 'POST' || init?.method === 'PUT',
      )
      expect(writes.map(([path]) => path)).toEqual([
        '/api/v1/downloads',
        '/api/v1/settings/credentials/huggingface',
        '/api/v1/downloads/job-1/retry',
      ])
      expect(writes[1][1]?.body).toBe(JSON.stringify({ value: 'test-canary-token' }))
    })
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())
  })

  it('applies live progress and confirms restart for the hf resume action', async () => {
    const { manager, fetcher } = setup({
      'GET /api/v1/downloads': () => Response.json([job]),
      'POST /api/v1/downloads/job-1/resume': () => Response.json({ ...job, state: 'queued' }),
    })
    navigate('Models')
    expect(await screen.findByText('Volume free space · 4 KiB')).toBeTruthy()
    expect(await screen.findByText('Paused')).toBeTruthy()
    fireEvent.click(screen.getByRole('button', { name: 'Actions for Example model' }))
    fireEvent.click(await screen.findByRole('menuitem', { name: 'Resume' }))
    const confirmation = await screen.findByRole('alertdialog', { name: 'Resume download?' })
    expect(within(confirmation).getByText(/restarts from 0%/)).toBeTruthy()
    fireEvent.click(within(confirmation).getByRole('button', { name: 'Resume' }))
    await waitFor(() =>
      expect(fetcher).toHaveBeenCalledWith(
        '/api/v1/downloads/job-1/resume',
        expect.objectContaining({ method: 'POST' }),
      ),
    )
    await screen.findByText('Download resumed.')
    act(() => {
      manager.onFrame({ type: 'download.updated', seq: 3, data: { ...job, state: 'downloading' } })
      manager.onFrame({
        type: 'download.progress',
        seq: 4,
        data: {
          id: job.id,
          bytes_done: 1024,
          bytes_total: 2048,
          speed_bps: 256,
          eta_s: 4,
          estimated: true,
        },
      })
    })
    expect(await screen.findByText('1 KiB / 2 KiB')).toBeTruthy()
    expect(screen.getByText('256 B/s')).toBeTruthy()
    expect(screen.getByText('ETA 0:04')).toBeTruthy()
    expect(screen.getByText('Estimated')).toBeTruthy()
    act(() => manager.onFrame({ type: 'download.removed', seq: 5, data: { id: job.id } }))
    expect(await screen.findByText('No downloads in the queue or history.')).toBeTruthy()
  })

  it('imports a URL and file and names the native export link', async () => {
    const importing = vi.fn<(init?: RequestInit) => Response>(() =>
      Response.json({ created: 1, skipped: 0, results: [] }, { status: 202 }),
    )
    vi.spyOn(browserFiles, 'pickJsonFile').mockImplementation((pick) => {
      const file = new File([], 'list.json')
      Object.defineProperty(file, 'text', {
        value: () => Promise.resolve(JSON.stringify([resource])),
      })
      pick(file)
    })
    setup({ 'POST /api/v1/downloads/import': importing })
    navigate('Models')
    fireEvent.change(screen.getByRole('textbox', { name: 'Resource list URL' }), {
      target: { value: pack.url },
    })
    fireEvent.click(screen.getByRole('button', { name: 'Import URL' }))
    await waitFor(() =>
      expect(importing).toHaveBeenCalledWith(
        expect.objectContaining({ body: JSON.stringify({ url: pack.url }) }),
      ),
    )
    const importFile = screen.getByRole<HTMLButtonElement>('button', { name: 'Import JSON file' })
    await waitFor(() => expect(importFile.disabled).toBe(false))
    fireEvent.click(importFile)
    await waitFor(() => {
      const body = importing.mock.lastCall?.[0]?.body
      if (typeof body !== 'string') throw new Error('Expected a JSON request body')
      expect(JSON.parse(body)).toEqual({ items: [resource] })
    })
    const download = screen.getByRole<HTMLAnchorElement>('link', { name: 'Export history' })
    download.addEventListener('click', (event) => event.preventDefault())
    fireEvent.click(download)
    expect(download.getAttribute('href')).toBe('/api/v1/downloads/export')
    expect(download.download).toMatch(/^export-download-list-\d{4}-\d{2}-\d{2}T.*Z\.json$/)
  })

  it('loads credential presence and supports session save and clear', async () => {
    let state = 'unset'
    setup({
      'GET /api/v1/settings': () =>
        Response.json({
          credentials: { civitai: { state }, huggingface: { state: 'env' } },
          auth_enabled: false,
        }),
      'PUT /api/v1/settings/credentials/civitai': () => {
        state = 'runtime'
        return ok()
      },
      'DELETE /api/v1/settings/credentials/civitai': () => {
        state = 'unset'
        return ok()
      },
      'POST /api/v1/settings/credentials/civitai/test': () => Response.json({ result: 'ok' }),
    })
    navigate('Settings')
    expect(await screen.findByText('From env')).toBeTruthy()
    const row = within(screen.getByRole('form', { name: 'CivitAI' }))
    const password = row.getByLabelText<HTMLInputElement>('CivitAI token')
    expect(password.value).toBe('')
    fireEvent.change(password, { target: { value: 'test-canary-token' } })
    fireEvent.click(row.getByRole('button', { name: 'Save' }))
    expect(await row.findByText('Set this session')).toBeTruthy()
    expect(password.value).toBe('')
    fireEvent.click(row.getByRole('button', { name: 'Test token' }))
    expect(await screen.findByText('The provider accepted the token.')).toBeTruthy()
    fireEvent.click(row.getByRole('button', { name: 'Clear' }))
    expect(await row.findByText('Not set')).toBeTruthy()
  })

  it('renames a model inside its selected category', async () => {
    let file = { name: 'local/model.safetensors', size: 1024, mtime_ms: 1 }
    const rename = vi.fn((init?: RequestInit) => {
      expect(init?.body).toBe(
        JSON.stringify({
          category: 'unet',
          name: file.name,
          new_name: 'renamed.safetensors',
        }),
      )
      file = { ...file, name: 'local/renamed.safetensors' }
      return Response.json(file)
    })
    setup({
      'GET /api/v1/library?category=unet': () => Response.json([file]),
      'POST /api/v1/library/rename': rename,
    })
    navigate('Models')
    fireEvent.keyDown(await screen.findByRole('combobox', { name: 'Library category' }), {
      key: 'ArrowDown',
    })
    const unet = await screen.findByRole('option', { name: 'unet' })
    fireEvent.pointerDown(unet)
    fireEvent.click(unet)
    fireEvent.click(await screen.findByRole('button', { name: `Rename ${file.name}` }))
    const dialog = await screen.findByRole('dialog', { name: 'Rename model' })
    const newName = within(dialog).getByRole<HTMLInputElement>('textbox', { name: 'New name' })
    expect(newName.value).toBe('model.safetensors')
    fireEvent.change(newName, { target: { value: 'renamed.safetensors' } })
    fireEvent.click(within(dialog).getByRole('button', { name: 'Rename' }))
    expect(await screen.findByText('local/renamed.safetensors')).toBeTruthy()
    expect(rename).toHaveBeenCalledOnce()
  })
})
