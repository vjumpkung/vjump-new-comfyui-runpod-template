import type { WsFrame } from './contracts/WsFrame'

const FRAME_TYPES = new Set([
  'hello',
  'resync',
  'runtime.status',
  'log.lines',
  'system.updated',
  'tunnel.updated',
  'catalog.updated',
  'download.updated',
  'download.progress',
  'download.removed',
  'token.required',
  'node.job',
  'node.item',
  'node.log',
])

export function wsUrl(location: Pick<Location, 'protocol' | 'host'>): string {
  const scheme = location.protocol === 'https:' ? 'wss:' : 'ws:'
  return `${scheme}//${location.host}/api/v1/ws`
}

/** Ignore unknown v1 events while keeping their session sequence numbers. */
export function parseFrame(raw: unknown): { seq: number; frame: WsFrame | null } | null {
  if (typeof raw !== 'string') return null
  let value: unknown
  try {
    value = JSON.parse(raw)
  } catch {
    return null
  }
  if (typeof value !== 'object' || value === null) return null
  const { type, seq, data } = value as Record<string, unknown>
  if (typeof type !== 'string' || typeof seq !== 'number' || !Number.isSafeInteger(seq) || seq < 0)
    return null
  if (typeof data !== 'object' || data === null || Array.isArray(data)) return null
  return { seq, frame: FRAME_TYPES.has(type) ? (value as WsFrame) : null }
}

export function reconnectDelay(attempt: number, random = Math.random()): number {
  const base = Math.min(10_000, 300 * 2 ** attempt)
  return Math.round(base * (0.8 + 0.4 * random))
}

interface WsHandlers {
  onFrame: (frame: WsFrame) => void
  onGap: () => void
  onDisconnect: () => void
}

/** A single active socket and reconnect timer. The first hello starts each session. */
export function connectWs({ onFrame, onGap, onDisconnect }: WsHandlers): { close: () => void } {
  let socket: WebSocket | undefined
  let timer: ReturnType<typeof setTimeout> | undefined
  let attempt = 0
  let disposed = false

  function disconnected(readyAt?: number) {
    if (disposed) return
    if (readyAt !== undefined && performance.now() - readyAt >= 30_000) attempt = 0
    onDisconnect()
    timer = setTimeout(open, reconnectDelay(attempt++))
  }

  function open() {
    let connection: WebSocket
    try {
      connection = new WebSocket(wsUrl(window.location))
    } catch {
      disconnected()
      return
    }
    socket = connection
    let lastSeq: number | undefined
    let readyAt: number | undefined
    connection.addEventListener('message', (event: MessageEvent<unknown>) => {
      if (disposed || socket !== connection) return
      const parsed = parseFrame(event.data)
      if (parsed === null) return
      const { seq, frame } = parsed
      if (lastSeq === undefined) {
        if (frame?.type !== 'hello') return
        readyAt = performance.now()
      } else {
        if (seq <= lastSeq || frame?.type === 'hello') return
        if (seq !== lastSeq + 1) onGap()
      }
      lastSeq = seq
      if (frame) onFrame(frame)
    })
    connection.addEventListener('close', () => {
      if (socket !== connection) return
      socket = undefined
      disconnected(readyAt)
    })
  }

  open()
  return {
    close() {
      disposed = true
      clearTimeout(timer)
      socket?.close()
    },
  }
}
