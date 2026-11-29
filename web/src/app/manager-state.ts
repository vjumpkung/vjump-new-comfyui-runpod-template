import { queryOptions, type QueryClient } from '@tanstack/react-query'
import { create } from 'zustand'

import { useTokenPrompts } from '@/features/models/token-prompts'
import { useLogStore } from '@/features/runtime/log-buffer'
import type { LogLine } from '@/shared/api/contracts/LogLine'
import type { RuntimeStatus } from '@/shared/api/contracts/RuntimeStatus'
import type { ServiceLink } from '@/shared/api/contracts/ServiceLink'
import type { SystemUpdated } from '@/shared/api/contracts/SystemUpdated'
import type { TunnelUpdate } from '@/shared/api/contracts/TunnelUpdate'
import type { WsFrame } from '@/shared/api/contracts/WsFrame'
import {
  getLinks,
  getLogs,
  getRuntime,
  getSystem,
  requestRuntimeAction,
  type RuntimeAction,
} from '@/shared/api/manager'
import { connectWs } from '@/shared/api/ws'

import { createDownloadState } from './download-state'
import { createNodeState } from './node-state'

export const useConnection = create<{
  status: 'connecting' | 'connected' | 'reconnecting'
  authEnabled?: boolean
}>()(() => ({ status: 'connecting' }))

export function applyTunnel(links: ServiceLink[], update: TunnelUpdate): ServiceLink[] {
  const current = links.filter((link) => link.service !== 'tunnel' || link.port !== update.port)
  if (update.state === 'up' && update.url) {
    current.push({
      service: 'tunnel',
      port: update.port,
      url: update.url,
      label: 'Tunnel',
      kind: 'absolute',
    })
  }
  return current
}

export function createManagerState(client: QueryClient) {
  const modelState = createDownloadState(client)
  const nodeState = createNodeState(client)
  let runtimeEvent: RuntimeStatus | undefined
  let systemEvent: SystemUpdated | undefined
  let tunnelEvents: Map<number, TunnelUpdate> | undefined
  let logSyncSignal: AbortSignal | undefined
  let logEpoch: string | undefined
  let logTarget = 0
  let recoveryGeneration = 0
  let pendingLogReset = false

  // Replay events that arrived during a request over its snapshot.
  const runtime = queryOptions({
    queryKey: ['runtime'],
    staleTime: Infinity,
    queryFn: async ({ signal }) => {
      const previous = runtimeEvent
      const snapshot = await getRuntime(signal)
      return runtimeEvent && runtimeEvent !== previous ? runtimeEvent : snapshot
    },
  })
  const system = queryOptions({
    queryKey: ['system'],
    staleTime: Infinity,
    queryFn: async ({ signal }) => {
      const previous = systemEvent
      const snapshot = await getSystem(signal)
      return systemEvent && systemEvent !== previous ? { ...snapshot, ...systemEvent } : snapshot
    },
  })
  const links = queryOptions({
    queryKey: ['links'],
    staleTime: Infinity,
    queryFn: async ({ signal }) => {
      const updates = new Map<number, TunnelUpdate>()
      tunnelEvents = updates
      try {
        let snapshot = await getLinks(signal)
        for (const update of updates.values()) snapshot = applyTunnel(snapshot, update)
        return snapshot
      } finally {
        if (tunnelEvents === updates) tunnelEvents = undefined
      }
    },
  })

  const logs = queryOptions({
    queryKey: ['logs'],
    staleTime: Infinity,
    retry: false,
    queryFn: async ({ signal }) => {
      logSyncSignal = signal
      const current = useLogStore.getState
      try {
        if (pendingLogReset) {
          current().reset()
          pendingLogReset = false
        }
        let target = logTarget
        let cursor = current().cursor ?? 0
        while (true) {
          const snapshot = await getLogs(cursor, signal)
          signal.throwIfAborted()
          target = Math.max(target, snapshot.next_seq - 1, logTarget)
          current().append(snapshot.lines)
          const next = current().cursor ?? 0
          if (next >= target || next === cursor) return next
          cursor = next
        }
      } finally {
        if (logSyncSignal === signal) logSyncSignal = undefined
      }
    },
  })

  function setRuntime(status: RuntimeStatus) {
    runtimeEvent = status
    client.setQueryData(runtime.queryKey, status)
  }

  async function runAction(action: RuntimeAction) {
    const previous = runtimeEvent
    const acknowledgement = await requestRuntimeAction(action)
    if (runtimeEvent === previous) setRuntime(acknowledgement)
  }

  function recoverLogs() {
    void client.invalidateQueries({ queryKey: logs.queryKey, refetchType: 'none' })
    // Query state exposes failures and a Retry button in the log viewer.
    void client.fetchQuery(logs).catch(() => undefined)
  }

  function refresh() {
    const generation = ++recoveryGeneration
    // Cancel earlier snapshots so resync always reads after the event that triggered it.
    void (async () => {
      await client.cancelQueries({
        predicate: (query) => query.queryKey[0] !== 'logs' || pendingLogReset,
      })
      if (generation !== recoveryGeneration) return
      void client.invalidateQueries({ predicate: (query) => query.queryKey[0] !== 'logs' })
      recoverLogs()
    })()
  }

  function applyLines(lines: LogLine[]) {
    if (lines.length === 0) return
    const cursor = useLogStore.getState().cursor
    logTarget = Math.max(logTarget, lines[lines.length - 1].seq)
    if (logSyncSignal || pendingLogReset) return
    if (cursor === undefined || lines[0].seq > cursor + 1) {
      recoverLogs()
    } else {
      useLogStore.getState().append(lines)
    }
  }

  function onFrame(frame: WsFrame) {
    switch (frame.type) {
      case 'hello': {
        const cursor = useLogStore.getState().cursor
        const epoch = frame.data.log_epoch
        const epochChanged = epoch !== undefined && logEpoch !== undefined && epoch !== logEpoch
        pendingLogReset ||=
          epochChanged || (cursor !== undefined && frame.data.log_next_seq <= cursor)
        logEpoch = epoch ?? logEpoch
        logTarget = frame.data.log_next_seq - 1
        refresh()
        setRuntime(frame.data.runtime)
        useConnection.setState({ status: 'connected', authEnabled: frame.data.auth_enabled })
        break
      }
      case 'resync':
        refresh()
        break
      case 'runtime.status':
        setRuntime(frame.data)
        break
      case 'system.updated': {
        const update = frame.data
        systemEvent = update
        client.setQueryData(system.queryKey, (snapshot) => snapshot && { ...snapshot, ...update })
        break
      }
      case 'tunnel.updated': {
        const update = frame.data
        tunnelEvents?.set(update.port, update)
        client.setQueryData(links.queryKey, (snapshot) => snapshot && applyTunnel(snapshot, update))
        break
      }
      case 'log.lines':
        applyLines(frame.data.lines)
        break
      case 'catalog.updated':
        void modelState.reloadCatalog()
        break
      case 'download.updated':
      case 'download.progress':
      case 'download.removed':
        modelState.onDownloadFrame(frame)
        break
      case 'node.job':
      case 'node.item':
      case 'node.log':
        nodeState.onNodeFrame(frame)
        break
      case 'token.required': {
        const { provider, reason, job_id: id } = frame.data
        useTokenPrompts.getState().enqueue(
          { provider, reason },
          id
            ? {
                key: id,
                run: () => modelState.runDownloadAction(id, 'retry'),
              }
            : undefined,
        )
        break
      }
    }
  }

  return {
    ...modelState,
    ...nodeState,
    runtime,
    system,
    links,
    logs,
    runAction,
    onFrame,
    connect: () =>
      connectWs({
        onFrame,
        onGap: refresh,
        onDisconnect: () => useConnection.setState({ status: 'reconnecting' }),
      }),
  }
}

export type ManagerState = ReturnType<typeof createManagerState>
