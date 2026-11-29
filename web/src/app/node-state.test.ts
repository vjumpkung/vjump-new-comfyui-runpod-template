import { QueryClient } from '@tanstack/react-query'
import { toast } from 'sonner'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import type { NodeItem } from '@/shared/api/contracts/NodeItem'
import type { NodeItemEvent } from '@/shared/api/contracts/NodeItemEvent'
import type { NodeJob } from '@/shared/api/contracts/NodeJob'
import type { NodeJobEvent } from '@/shared/api/contracts/NodeJobEvent'
import type { NodeJobSummary } from '@/shared/api/contracts/NodeJobSummary'
import type { NodeLogEvent } from '@/shared/api/contracts/NodeLogEvent'
import { createNodeJob, getNodeJob, listNodeJobs } from '@/shared/api/nodes'

import { createManagerState } from './manager-state'
import { applyNodeFrame, summarizeNodeJob, type NodeFrame } from './node-state'

vi.mock('@/shared/api/nodes')
vi.mock('sonner', () => ({ toast: { success: vi.fn(), warning: vi.fn(), error: vi.fn() } }))

const item = (index: number, overrides: Partial<NodeItem> = {}): NodeItem => ({
  index,
  url: `https://github.com/o/r${index}`,
  repository: `r${index}`,
  status: 'queued',
  dependency_method: null,
  message: 'Waiting to install.',
  logs: [],
  ...overrides,
})
const job = (id = 'j1', overrides: Partial<NodeJob> = {}): NodeJob => ({
  job_id: id,
  status: 'queued',
  message: 'Queued 2 custom node(s) for installation.',
  restarted: false,
  created_at: 1_700_000_000_000,
  results: [item(0), item(1)],
  ...overrides,
})
let seq = 1
const jobFrame = (data: Partial<NodeJobEvent> = {}): NodeFrame => ({
  type: 'node.job',
  seq: ++seq,
  data: {
    job_id: 'j1',
    status: 'running',
    message: 'Installing 2 custom node(s).',
    restarted: false,
    ...data,
  },
})
const itemFrame = (data: Partial<NodeItemEvent> = {}): NodeFrame => ({
  type: 'node.item',
  seq: ++seq,
  data: {
    job_id: 'j1',
    index: 0,
    url: 'https://github.com/o/r0',
    repository: 'r0',
    status: 'installing',
    dependency_method: null,
    message: 'Installing...',
    ...data,
  },
})
const logFrame = (data: Partial<NodeLogEvent> = {}): NodeFrame => ({
  type: 'node.log',
  seq: ++seq,
  data: { job_id: 'j1', index: 0, line: 'Cloning', ...data },
})

function deferred<T>() {
  let resolve!: (value: T) => void
  const promise = new Promise<T>((done) => {
    resolve = done
  })
  return { promise, resolve }
}

function setup() {
  const client = new QueryClient({
    defaultOptions: { queries: { retry: false, gcTime: Infinity } },
  })
  return { client, manager: createManagerState(client) }
}

beforeEach(() => {
  vi.resetAllMocks()
  vi.mocked(listNodeJobs).mockResolvedValue([])
})

describe('node job frame reducer', () => {
  it('replaces job fields on node.job', () => {
    const next = applyNodeFrame(job(), jobFrame({ status: 'completed', restarted: true }))
    expect(next).toMatchObject({ status: 'completed', restarted: true, results: job().results })
  })

  it('replaces item fields on node.item and keeps the log', () => {
    const start = job('j1', { results: [item(0, { logs: ['a'] }), item(1)] })
    const next = applyNodeFrame(
      start,
      itemFrame({
        status: 'installed',
        dependency_method: 'requirements.txt',
        message: 'Installed r0.',
      }),
    )
    expect(next.results[0]).toEqual({
      ...start.results[0],
      status: 'installed',
      dependency_method: 'requirements.txt',
      message: 'Installed r0.',
    })
    expect(next.results[1]).toBe(start.results[1])
  })

  it('appends log lines and keeps the newest 200', () => {
    let current = job()
    for (let i = 0; i < 205; i++) current = applyNodeFrame(current, logFrame({ line: `line ${i}` }))
    expect(current.results[0].logs).toHaveLength(200)
    expect(current.results[0].logs[0]).toBe('line 5')
    expect(current.results[0].logs[199]).toBe('line 204')
    expect(current.results[1].logs).toEqual([])
  })

  it('ignores frames for other jobs and unknown items, and log frames on summaries', () => {
    const start = job()
    expect(applyNodeFrame(start, jobFrame({ job_id: 'other' }))).toBe(start)
    expect(applyNodeFrame(start, itemFrame({ index: 9 }))).toBe(start)
    expect(applyNodeFrame(start, logFrame({ index: 9 }))).toBe(start)
    const summary = summarizeNodeJob(start)
    expect(summary.results[0]).not.toHaveProperty('logs')
    expect(applyNodeFrame(summary, logFrame()).results[0]).toBe(summary.results[0])
    expect(applyNodeFrame(summary, itemFrame({ status: 'failed' })).results[0].status).toBe(
      'failed',
    )
  })
})

describe('node job state', () => {
  it('applies frames to the list and detail caches and counts a log line once', async () => {
    const { client, manager } = setup()
    vi.mocked(listNodeJobs).mockResolvedValue([summarizeNodeJob(job())])
    vi.mocked(getNodeJob).mockResolvedValue(job())
    await client.fetchQuery(manager.nodeJobs)
    await client.fetchQuery(manager.nodeJob('j1'))
    manager.onFrame(jobFrame())
    manager.onFrame(itemFrame())
    manager.onFrame(logFrame({ line: 'Cloning' }))
    const list = client.getQueryData(manager.nodeJobs.queryKey)
    const detail = client.getQueryData(manager.nodeJob('j1').queryKey)
    expect(list?.[0].status).toBe('running')
    expect(list?.[0].results[0].status).toBe('installing')
    expect(list?.[0].results[0]).not.toHaveProperty('logs')
    expect(detail?.results[0].logs).toEqual(['Cloning'])
    expect(getNodeJob).toHaveBeenCalledTimes(1)
  })

  it('marks the list stale when a frame names an unknown job, but only once it is cached', async () => {
    const { client, manager } = setup()
    manager.onFrame(jobFrame())
    expect(client.getQueryState(manager.nodeJobs.queryKey)).toBeUndefined()
    await client.fetchQuery(manager.nodeJobs)
    manager.onFrame(itemFrame({ job_id: 'unknown' }))
    expect(client.getQueryState(manager.nodeJobs.queryKey)?.isInvalidated).toBe(true)
  })

  it('replays job and item frames that arrived during a snapshot but not log lines', async () => {
    const { client, manager } = setup()
    const snapshot = deferred<NodeJob>()
    vi.mocked(getNodeJob).mockReturnValue(snapshot.promise)
    const fetching = client.fetchQuery(manager.nodeJob('j1'))
    manager.onFrame(itemFrame({ status: 'installed', message: 'Installed r0.' }))
    manager.onFrame(logFrame())
    manager.onFrame(jobFrame({ job_id: 'other', status: 'failed' }))
    snapshot.resolve(job())
    const result = await fetching
    expect(result.results[0]).toMatchObject({ status: 'installed', logs: [] })
    expect(result.status).toBe('queued')
  })

  it('replays frames over a list snapshot', async () => {
    const { client, manager } = setup()
    const snapshot = deferred<NodeJobSummary[]>()
    vi.mocked(listNodeJobs).mockReturnValue(snapshot.promise)
    const fetching = client.fetchQuery(manager.nodeJobs)
    manager.onFrame(jobFrame({ status: 'partial' }))
    snapshot.resolve([summarizeNodeJob(job())])
    expect((await fetching)[0].status).toBe('partial')
  })

  it('submits a job, shows it at once and reloads the node queries', async () => {
    const { client, manager } = setup()
    const older = summarizeNodeJob(job('old', { status: 'completed' }))
    vi.mocked(listNodeJobs).mockResolvedValue([older])
    await client.fetchQuery(manager.nodeJobs)
    vi.mocked(createNodeJob).mockResolvedValue(job('j1', { results: [item(0, { logs: ['x'] })] }))
    vi.mocked(getNodeJob).mockResolvedValue(job())
    const created = await manager.submitNodeJob(['https://github.com/o/r0'])
    expect(createNodeJob).toHaveBeenCalledWith(['https://github.com/o/r0'])
    expect(created.job_id).toBe('j1')
    const list = client.getQueryData(manager.nodeJobs.queryKey)
    expect(list?.map((entry) => entry.job_id)).toEqual(['j1', 'old'])
    expect(list?.[0].results[0]).not.toHaveProperty('logs')
    expect(client.getQueryData(manager.nodeJob('j1').queryKey)?.results[0].logs).toEqual(['x'])
    expect(client.getQueryState(manager.nodeJobs.queryKey)?.isInvalidated).toBe(true)
    expect(client.getQueryState(manager.nodeJob('j1').queryKey)?.isInvalidated).toBe(true)
  })

  it.each([
    ['completed', false, 'success', 'Custom nodes installed.', undefined],
    ['partial', true, 'warning', 'Some custom nodes could not be installed.', 'ComfyUI restarted'],
    ['failed', false, 'error', 'Custom node installation failed.', undefined],
  ] as const)(
    'announces a %s job submitted here once, as a %s toast',
    async (status, restarted, level, title, description) => {
      const { manager } = setup()
      vi.mocked(createNodeJob).mockResolvedValue(job())
      await manager.submitNodeJob(['https://github.com/o/r0'])
      manager.onFrame(jobFrame({ status: 'running' }))
      expect(toast[level]).not.toHaveBeenCalled()
      manager.onFrame(jobFrame({ status, restarted }))
      manager.onFrame(jobFrame({ status, restarted }))
      expect(toast[level]).toHaveBeenCalledOnce()
      expect(toast[level]).toHaveBeenCalledWith(title, { description })
    },
  )

  it('stays silent for jobs started elsewhere', () => {
    const { manager } = setup()
    manager.onFrame(jobFrame({ status: 'completed' }))
    expect(toast.success).not.toHaveBeenCalled()
  })
})
