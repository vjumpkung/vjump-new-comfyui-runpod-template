/** One WebSocket event frame: `{type, seq, data}` (`04-contracts.md`). */
export interface WsFrame {
  type: string
  seq: number
  data: unknown
}

/** The handle returned by `connectWs`. */
export interface WsConnection {
  close: () => void
}

/** `ws://` or `wss://` URL for `/api/v1/ws`, built from the page location. */
export function wsUrl(location: Pick<Location, 'protocol' | 'host'>): string {
  const scheme = location.protocol === 'https:' ? 'wss:' : 'ws:'
  return `${scheme}//${location.host}/api/v1/ws`
}

/** Parses a raw message into a frame; `null` when it is not a well-formed frame. */
export function parseFrame(raw: unknown): WsFrame | null {
  if (typeof raw !== 'string') return null
  let value: unknown
  try {
    value = JSON.parse(raw)
  } catch {
    return null
  }
  if (typeof value !== 'object' || value === null) return null
  const { type, seq, data } = value as Record<string, unknown>
  if (typeof type !== 'string' || typeof seq !== 'number') return null
  return { type, seq, data }
}

/**
 * Opens the one WebSocket to the manager and passes each well-formed frame to `onFrame`.
 * Reconnect, gap detection and resync arrive with the first WS consumer (PH2).
 */
export function connectWs(onFrame: (frame: WsFrame) => void): WsConnection {
  const socket = new WebSocket(wsUrl(window.location))
  socket.addEventListener('message', (event: MessageEvent<unknown>) => {
    const frame = parseFrame(event.data)
    if (frame) onFrame(frame)
  })
  return { close: () => socket.close() }
}
