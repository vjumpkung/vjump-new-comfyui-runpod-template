import { QueryClient, QueryClientProvider } from '@tanstack/react-query'
import { act, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import type { NodeItem } from '@/shared/api/contracts/NodeItem'
import type { NodeJob } from '@/shared/api/contracts/NodeJob'
import { installMatchMedia } from '@/shared/testing/match-media'

import { App } from './App'
import { createManagerState, useConnection } from './manager-state'
import { applyNodeFrame, summarizeNodeJob, type NodeFrame } from './node-state'

const system = {
  platform: 'local',
  gpus: [],
  torch: { state: 'pending' },
  disks: [{ mount: '/', free: 1024, total: 2048 }],
  versions: { manager: '1', commit: 'sha' },
  secure_hint: 'http',
}
const first = 'https://github.com/owner/first'
const second = 'https://github.com/owner/second.git'

const item = (index: number, overrides: Partial<NodeItem> = {}): NodeItem => ({
  index,
  url: `https://github.com/owner/r${index}`,
  repository: `r${index}`,
  status: 'queued',
  dependency_method: null,
  message: 'Waiting to install.',
  logs: [],
  ...overrides,
})
const queued = (id: string, urls: string[]): NodeJob => ({
  job_id: id,
  status: 'queued',
  message: `Queued ${urls.length} custom node(s) for installation.`,
  restarted: false,
  created_at: 1_700_000_000_000,
  results: urls.map((url, index) =>
    item(index, {
      url,
      repository: url
        .split('/')
        .pop()!
        .replace(/\.git$/, ''),
    }),
  ),
})

type Route = (init?: RequestInit) => Response
const error = (status: number, code: string, details?: object) =>
  Response.json({ error: { code, message: code, details } }, { status })

function setup(routes: Record<string, Route> = {}, server = new Map<string, NodeJob>()) {
  const handlers: Record<string, Route> = {
    'GET /api/v1/system': () => Response.json(system),
    'GET /api/v1/runtime': () => Response.json({ state: 'stopped', since_ms: 1 }),
    'GET /api/v1/links': () => Response.json([]),
    'GET /api/v1/nodes/jobs': () =>
      Response.json([...server.values()].reverse().map(summarizeNodeJob)),
    ...routes,
  }
  const fetcher = vi.fn((path: string, init?: RequestInit) => {
    const detail = /^\/api\/v1\/nodes\/jobs\/(\w+)$/.exec(path)
    const found = detail && server.get(detail[1])
    const handler = handlers[`${init?.method ?? 'GET'} ${path}`]
    return Promise.resolve(
      handler?.(init) ?? (found ? Response.json(found) : new Response(null, { status: 404 })),
    )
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
  return {
    fetcher,
    /** Delivers a frame to the page and to the fake server's copy of the job. */
    emit(frame: NodeFrame) {
      const job = server.get(frame.data.job_id)
      if (job) server.set(job.job_id, applyNodeFrame(job, frame))
      act(() => manager.onFrame(frame))
    },
  }
}

const calls = (fetcher: ReturnType<typeof setup>['fetcher'], path: string) =>
  fetcher.mock.calls.filter(([url]) => url === path).length

function navigate(name: string) {
  const link = screen.getAllByRole<HTMLAnchorElement>('link', { name })[0]
  window.history.pushState(null, '', link.hash)
  fireEvent(window, new Event('hashchange'))
}

function addUrls(...urls: string[]) {
  const textbox = screen.getByRole('textbox', { name: 'Git repository URLs' })
  fireEvent.change(textbox, { target: { value: urls.join('\n') } })
  fireEvent.click(screen.getByRole('button', { name: 'Add to list' }))
}

beforeEach(() => {
  window.history.replaceState(null, '', '/')
  useConnection.setState({ status: 'connecting', authEnabled: undefined })
  installMatchMedia({})
})
afterEach(() => vi.restoreAllMocks())

describe('PH4 custom node flows', () => {
  it('preserves the install list and offers restart after disabling a node', async () => {
    const node = {
      name: 'example',
      enabled: true,
      remote: first,
      branch: 'main',
      commit: '1234567890abcdef',
      dirty: false,
    }
    const disable = vi.fn(() => {
      node.enabled = false
      return Response.json(node)
    })
    const restart = vi.fn(() => Response.json({ state: 'starting', since_ms: 2 }))
    setup({
      'GET /api/v1/nodes': () => Response.json([node]),
      'POST /api/v1/nodes/example/disable': disable,
      'POST /api/v1/runtime/restart': restart,
    })
    navigate('Custom nodes')
    addUrls(first)
    fireEvent.click(screen.getByRole('tab', { name: 'Installed' }))
    fireEvent.click(await screen.findByRole('button', { name: 'Disable example' }))
    expect(await screen.findByRole('button', { name: 'Enable example' })).toBeTruthy()
    expect(disable).toHaveBeenCalledOnce()
    fireEvent.click(await screen.findByRole('button', { name: 'Restart ComfyUI' }))
    const dialog = await screen.findByRole('alertdialog', { name: 'Restart ComfyUI?' })
    expect(restart).not.toHaveBeenCalled()
    fireEvent.click(within(dialog).getByRole('button', { name: 'Restart' }))
    await waitFor(() => expect(restart).toHaveBeenCalledOnce())
    fireEvent.click(screen.getByRole('tab', { name: 'Install' }))
    expect(screen.getByRole('button', { name: `Remove ${first}` })).toBeTruthy()
  })

  it('validates pasted URLs, installs the valid rows and follows the job live', async () => {
    const server = new Map<string, NodeJob>()
    const post = vi.fn((init?: RequestInit) => {
      const body = JSON.parse(init?.body as string) as { urls: string[] }
      const created = queued('j1', body.urls)
      server.set(created.job_id, created)
      return Response.json(created, { status: 202 })
    })
    const view = setup({ 'POST /api/v1/nodes/jobs': post }, server)
    navigate('Custom nodes')
    expect(
      await screen.findByText("Installing runs the repository's code on this machine."),
    ).toBeTruthy()
    expect(await screen.findByText('No repositories added yet.')).toBeTruthy()
    const install = screen.getByRole<HTMLButtonElement>('button', { name: 'Install' })
    expect(install.disabled).toBe(true)

    addUrls(
      first,
      'http://github.com/owner/insecure',
      first,
      'https://user@github.com/owner/credentials',
      second,
      'https://github.com/owner',
    )
    const pending = within(screen.getByRole('region', { name: 'Repositories to install' }))
    expect(pending.getAllByRole('row')).toHaveLength(7)
    expect(pending.getByText('Use an https:// URL.')).toBeTruthy()
    expect(pending.getByText('Already in the list.')).toBeTruthy()
    expect(pending.getByText('Remove the credentials from the URL.')).toBeTruthy()
    expect(pending.getByText('Add the owner and repository name.')).toBeTruthy()
    expect(pending.getAllByText('Ready')).toHaveLength(2)
    expect(install.disabled).toBe(false)

    fireEvent.click(screen.getByRole('button', { name: 'Remove http://github.com/owner/insecure' }))
    expect(screen.queryByText('Use an https:// URL.')).toBeNull()
    fireEvent.click(install)
    await waitFor(() =>
      expect(post).toHaveBeenCalledWith(
        expect.objectContaining({ body: JSON.stringify({ urls: [first, second] }) }),
      ),
    )
    expect(await screen.findByRole('button', { name: 'Installing 0/2…' })).toBeTruthy()
    // The rows that were sent leave the table. The rejected ones stay.
    await waitFor(() => expect(pending.getAllByRole('row')).toHaveLength(3))
    const progress = within(screen.getByRole('region', { name: 'Progress' }))
    expect((await progress.findAllByText('Waiting to install.')).length).toBe(2)
    expect(progress.getByRole('rowheader', { name: 'first' })).toBeTruthy()
    expect(progress.getByRole('rowheader', { name: 'second' })).toBeTruthy()
    await waitFor(() => expect(calls(view.fetcher, '/api/v1/nodes/jobs/j1')).toBe(1))
    await act(async () => {})

    const base = { job_id: 'j1', url: first, repository: 'first' }
    view.emit({
      type: 'node.job',
      seq: 2,
      data: {
        job_id: 'j1',
        status: 'running',
        message: 'Installing 2 custom node(s).',
        restarted: false,
      },
    })
    view.emit({
      type: 'node.item',
      seq: 3,
      data: {
        ...base,
        index: 0,
        status: 'installing',
        dependency_method: null,
        message: 'Installing...',
      },
    })
    view.emit({
      type: 'node.log',
      seq: 4,
      data: { job_id: 'j1', index: 0, line: 'Cloning ' + first },
    })
    view.emit({
      type: 'node.log',
      seq: 5,
      data: { job_id: 'j1', index: 0, line: 'Running install.py' },
    })
    view.emit({
      type: 'node.item',
      seq: 6,
      data: {
        ...base,
        index: 0,
        status: 'installed',
        dependency_method: 'requirements.txt',
        message: 'Installed first.',
      },
    })
    expect(await screen.findByRole('button', { name: 'Installing 1/2…' })).toBeTruthy()
    expect(progress.getByText('Installed first.')).toBeTruthy()
    expect(progress.getByText('requirements.txt')).toBeTruthy()
    const logs = progress.getByRole('button', { name: 'Logs (2)' })
    expect(screen.queryByRole('dialog')).toBeNull()
    fireEvent.click(logs)
    const logDialog = await screen.findByRole('dialog', { name: 'Install log for first' })
    expect(
      within(logDialog).getByRole('region', { name: 'Install log for first' }).textContent,
    ).toBe(`Cloning ${first}\nRunning install.py`)
    fireEvent.click(within(logDialog).getByRole('button', { name: 'Close' }))
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull())

    view.emit({
      type: 'node.item',
      seq: 7,
      data: {
        job_id: 'j1',
        index: 1,
        url: second,
        repository: 'second',
        status: 'failed',
        dependency_method: null,
        message: 'Clone failed.',
      },
    })
    view.emit({
      type: 'node.job',
      seq: 8,
      data: {
        job_id: 'j1',
        status: 'partial',
        message: 'Processed 2 custom node(s): 1 installed, 0 already installed, 1 failed.',
        restarted: true,
      },
    })
    expect(await screen.findByText('Some custom nodes could not be installed.')).toBeTruthy()
    expect(screen.getByText('ComfyUI restarted')).toBeTruthy()
    expect(await screen.findByRole('button', { name: 'Install' })).toBeTruthy()
    const history = within(screen.getByRole('region', { name: 'History' }))
    expect(history.getByText('Partial')).toBeTruthy()
    expect(history.getByText('2')).toBeTruthy()
    expect(progress.getByText('Failed')).toBeTruthy()
  })

  it('explains a busy server and shows the server messages for rejected rows', async () => {
    const created = queued('j2', [first])
    const post = vi
      .fn<(init?: RequestInit) => Response>()
      .mockReturnValueOnce(error(409, 'busy'))
      .mockReturnValueOnce(
        error(422, 'invalid', {
          fields: [
            { field: 'urls[1]', message: 'Repository URL must have at least two segments.' },
          ],
        }),
      )
      .mockReturnValueOnce(Response.json(created, { status: 202 }))
    setup({ 'POST /api/v1/nodes/jobs': post })
    navigate('Custom nodes')
    await screen.findByText('No repositories added yet.')
    addUrls(first, second)
    const install = screen.getByRole('button', { name: 'Install' })

    fireEvent.click(install)
    expect(
      await screen.findByText(
        'Resource Manager is busy. Wait for the current action to finish and try again.',
      ),
    ).toBeTruthy()
    expect(screen.getAllByText('Ready')).toHaveLength(2)

    fireEvent.click(await screen.findByRole('button', { name: 'Install' }))
    expect(await screen.findByText('Repository URL must have at least two segments.')).toBeTruthy()
    expect(screen.getAllByText('Ready')).toHaveLength(1)

    fireEvent.click(await screen.findByRole('button', { name: 'Install' }))
    await waitFor(() => expect(post).toHaveBeenCalledTimes(3))
    expect(post).toHaveBeenLastCalledWith(
      expect.objectContaining({ body: JSON.stringify({ urls: [first] }) }),
    )
    // The rejected row is still listed so that it can be fixed or removed.
    expect(screen.getByText('Repository URL must have at least two segments.')).toBeTruthy()
  })

  it('lists the saved jobs and shows the logs of the one that is picked', async () => {
    const newest: NodeJob = {
      ...queued('j2', [first]),
      status: 'completed',
      message: 'Processed 1 custom node(s): 1 installed, 0 already installed, 0 failed.',
      results: [
        item(0, {
          url: first,
          repository: 'first',
          status: 'installed',
          dependency_method: 'install.py',
          message: 'Installed first.',
          logs: ['Cloning', 'Running install.py'],
        }),
      ],
    }
    const older: NodeJob = {
      ...queued('j1', [second, 'https://github.com/owner/third']),
      status: 'partial',
      created_at: 1_699_000_000_000,
      results: [
        item(0, {
          status: 'failed',
          repository: 'second',
          message: 'Could not clone.',
          logs: ['boom'],
        }),
        item(1, {
          status: 'already_installed',
          repository: 'third',
          dependency_method: 'none',
          message: "Custom node 'third' is already installed.",
        }),
      ],
    }
    setup({}, new Map([older, newest].map((job) => [job.job_id, job])))
    navigate('Custom nodes')
    const history = within(await screen.findByRole('region', { name: 'History' }))
    const rows = history.getAllByRole('button')
    expect(rows).toHaveLength(2)
    expect(rows[0].textContent).toMatch(/Nov 1[45], 2023/)
    expect(rows[0].getAttribute('aria-pressed')).toBe('true')
    await screen.findByText('Installed first.')
    // The region is rebuilt while another job loads, so it is looked up each time.
    const progress = () => within(screen.getByRole('region', { name: 'Progress' }))
    expect(progress().getByText('install.py')).toBeTruthy()

    fireEvent.click(rows[1])
    expect(await screen.findByText('Could not clone.')).toBeTruthy()
    expect(rows[1].getAttribute('aria-pressed')).toBe('true')
    expect(progress().getByText('Already installed')).toBeTruthy()
    expect(progress().getByText('None')).toBeTruthy()
    fireEvent.click(progress().getByRole('button', { name: 'Logs (1)' }))
    const logDialog = await screen.findByRole('dialog', { name: 'Install log for second' })
    expect(
      within(logDialog).getByRole('region', { name: 'Install log for second' }).textContent,
    ).toBe('boom')
  })

  it('shows empty states before any install', async () => {
    setup()
    navigate('Custom nodes')
    expect(await screen.findByText('No custom node installs yet.')).toBeTruthy()
    expect(screen.getByText('Start an install to follow its progress.')).toBeTruthy()
  })
})
