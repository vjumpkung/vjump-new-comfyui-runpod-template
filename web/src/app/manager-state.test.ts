import { QueryClient } from '@tanstack/react-query'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import { useLogStore } from '@/features/runtime/log-buffer'
import type { LogLine } from '@/shared/api/contracts/LogLine'
import type { RuntimeStatus } from '@/shared/api/contracts/RuntimeStatus'
import type { ServiceLink } from '@/shared/api/contracts/ServiceLink'
import type { SystemInfo } from '@/shared/api/contracts/SystemInfo'
import type { WsFrame } from '@/shared/api/contracts/WsFrame'
import {
  getLinks,
  getLogs,
  getRuntime,
  getSystem,
  requestRuntimeAction,
} from '@/shared/api/manager'

import { createManagerState, useConnection } from './manager-state'

vi.mock('@/shared/api/manager')

const runtime: RuntimeStatus = { state: 'stopped', since_ms: 1 }
const system: SystemInfo = {
  platform: 'local',
  gpus: [],
  disks: [],
  torch: { state: 'pending' },
  versions: { manager: '1', commit: 'sha' },
  secure_hint: 'http',
}
const comfy: ServiceLink = { service: 'comfyui', label: 'ComfyUI', port: 8188, kind: 'same_host' }
const line = (seq: number, text = String(seq), replace_last = false): LogLine => ({
  seq,
  text,
  replace_last,
  ts_ms: seq,
})
const hello = (log_next_seq: number, log_epoch: string): WsFrame => ({
  type: 'hello',
  seq: 1,
  data: { server_version: '1', auth_enabled: false, runtime, log_next_seq, log_epoch },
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
  useLogStore.getState().reset()
  useConnection.setState({ status: 'connecting', authEnabled: undefined })
  vi.mocked(getRuntime).mockResolvedValue(runtime)
  vi.mocked(getSystem).mockResolvedValue(system)
  vi.mocked(getLinks).mockResolvedValue([comfy])
  vi.mocked(getLogs).mockResolvedValue({ lines: [], first_seq: 1, next_seq: 1 })
})

describe('realtime manager state', () => {
  it('replays runtime, system and tunnel events over snapshots that started earlier', async () => {
    const { client, manager } = setup()
    const initialRuntime = deferred<RuntimeStatus>()
    const initialSystem = deferred<SystemInfo>()
    const initialLinks = deferred<ServiceLink[]>()
    vi.mocked(getRuntime).mockReturnValue(initialRuntime.promise)
    vi.mocked(getSystem).mockReturnValue(initialSystem.promise)
    vi.mocked(getLinks).mockReturnValue(initialLinks.promise)
    const fetching = Promise.all([
      client.fetchQuery(manager.runtime),
      client.fetchQuery(manager.system),
      client.fetchQuery(manager.links),
    ])

    const starting: RuntimeStatus = { state: 'starting', since_ms: 2 }
    const torch = { state: 'ok', cuda_available: true } as const
    const url = 'https://test.trycloudflare.com/'
    manager.onFrame({ type: 'runtime.status', seq: 2, data: starting })
    const memory = { used: 1024, total: 2048 }
    manager.onFrame({
      type: 'system.updated',
      seq: 3,
      data: { gpus: [], disks: [], cpu_percent: 12, memory, torch },
    })
    manager.onFrame({ type: 'tunnel.updated', seq: 4, data: { port: 8188, state: 'up', url } })

    initialRuntime.resolve(runtime)
    initialSystem.resolve(system)
    initialLinks.resolve([comfy])
    await fetching

    expect(client.getQueryData(manager.runtime.queryKey)).toEqual(starting)
    expect(client.getQueryData(manager.system.queryKey)).toEqual({
      ...system,
      cpu_percent: 12,
      memory,
      torch,
    })
    expect(client.getQueryData(manager.links.queryKey)).toEqual([
      comfy,
      expect.objectContaining({ url }),
    ])

    manager.onFrame({ type: 'tunnel.updated', seq: 5, data: { port: 8188, state: 'down' } })
    expect(client.getQueryData(manager.links.queryKey)).toEqual([comfy])
    manager.onFrame({
      type: 'system.updated',
      seq: 6,
      data: { gpus: [], disks: [], torch: { state: 'failed' } },
    })
    expect(client.getQueryData(manager.system.queryKey)?.torch.state).toBe('failed')
  })

  it('keeps a runtime event received during a control request', async () => {
    const { client, manager } = setup()
    const request = deferred<RuntimeStatus>()
    vi.mocked(requestRuntimeAction).mockReturnValue(request.promise)
    const posting = manager.runAction('start')
    const running = { state: 'running', since_ms: 3 } as const
    manager.onFrame({ type: 'runtime.status', seq: 2, data: running })
    request.resolve({ state: 'starting', since_ms: 2 })
    await posting
    expect(client.getQueryData(manager.runtime.queryKey)).toEqual(running)
    vi.mocked(requestRuntimeAction).mockResolvedValue({ state: 'stopping', since_ms: 4 })
    await manager.runAction('stop')
    expect(client.getQueryData(manager.runtime.queryKey)?.state).toBe('stopping')
  })

  it('loads paged history and catches a live frame that arrives before the snapshot', async () => {
    const { client, manager } = setup()
    const firstPage = deferred<Awaited<ReturnType<typeof getLogs>>>()
    vi.mocked(getLogs)
      .mockReturnValueOnce(firstPage.promise)
      .mockResolvedValueOnce({
        lines: [line(3), line(4, 'updated', true)],
        first_seq: 1,
        next_seq: 5,
      })

    const fetching = client.fetchQuery(manager.logs)
    manager.onFrame({ type: 'log.lines', seq: 2, data: { lines: [line(4, 'updated', true)] } })
    firstPage.resolve({ lines: [line(1), line(2)], first_seq: 1, next_seq: 4 })
    await fetching
    expect(vi.mocked(getLogs).mock.calls.map(([cursor]) => cursor)).toEqual([0, 2])
    expect(useLogStore.getState().rows.map(({ text }) => text)).toEqual(['1', '2', 'updated'])

    manager.onFrame({ type: 'log.lines', seq: 3, data: { lines: [line(4), line(5)] } })
    expect(useLogStore.getState().rows.map(({ text }) => text)).toEqual(['1', '2', 'updated', '5'])
  })

  it('resyncs missing log lines and preserves the clear-view cursor on reconnect to the same epoch', async () => {
    const { manager } = setup()
    vi.mocked(getLogs).mockResolvedValueOnce({
      lines: [line(1), line(2)],
      first_seq: 1,
      next_seq: 3,
    })
    manager.onFrame(hello(3, 'a'))
    await vi.waitFor(() => expect(useLogStore.getState().cursor).toBe(2))
    expect(useConnection.getState()).toEqual({ status: 'connected', authEnabled: false })

    useLogStore.getState().clear()
    vi.mocked(getLogs).mockResolvedValueOnce({
      lines: [line(3), line(4)],
      first_seq: 1,
      next_seq: 5,
    })
    manager.onFrame(hello(5, 'a'))
    await vi.waitFor(() => expect(useLogStore.getState().cursor).toBe(4))
    expect(vi.mocked(getLogs).mock.calls.map(([cursor]) => cursor)).toEqual([0, 2])
    expect(useLogStore.getState().rows.map(({ seq }) => seq)).toEqual([3, 4])

    vi.mocked(getLogs).mockResolvedValueOnce({
      lines: [line(5), line(6)],
      first_seq: 1,
      next_seq: 7,
    })
    manager.onFrame({ type: 'log.lines', seq: 2, data: { lines: [line(6)] } })
    await vi.waitFor(() => expect(useLogStore.getState().cursor).toBe(6))
    expect(useLogStore.getState().rows.map(({ seq }) => seq)).toEqual([3, 4, 5, 6])

    vi.mocked(getLogs).mockResolvedValueOnce({ lines: [line(7)], first_seq: 1, next_seq: 8 })
    manager.onFrame({ type: 'resync', seq: 3, data: { reason: 'overflow' } })
    await vi.waitFor(() => expect(useLogStore.getState().cursor).toBe(7))
  })

  it('discards the prior log cursor when the epoch changes even if the new cursor is higher', async () => {
    const { manager } = setup()
    vi.mocked(getLogs).mockResolvedValueOnce({ lines: [line(1, 'old')], first_seq: 1, next_seq: 2 })
    manager.onFrame(hello(2, 'a'))
    await vi.waitFor(() => expect(useLogStore.getState().cursor).toBe(1))

    vi.mocked(getLogs).mockResolvedValueOnce({
      lines: [line(1, 'new'), line(2, 'next')],
      first_seq: 1,
      next_seq: 3,
    })
    manager.onFrame(hello(3, 'b'))
    await vi.waitFor(() => expect(useLogStore.getState().cursor).toBe(2))
    expect(vi.mocked(getLogs).mock.calls.map(([cursor]) => cursor)).toEqual([0, 0])
    expect(useLogStore.getState().rows.map(({ text }) => text)).toEqual(['new', 'next'])
  })
})
