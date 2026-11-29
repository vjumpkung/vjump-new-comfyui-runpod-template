import { create } from 'zustand'

import type { LogLine } from '@/shared/api/contracts/LogLine'

export const MAX_LOG_LINES = 10_000
export const MAX_LOG_BYTES = 4 * 1024 * 1024
const encoder = new TextEncoder()

interface LogRow extends LogLine {
  bytes: number
}

export interface LogBuffer {
  rows: LogRow[]
  bytes: number
  cursor: number | undefined
}

export function emptyLogBuffer(cursor?: number): LogBuffer {
  return { rows: [], bytes: 0, cursor }
}

/** The cursor is independent of displayed rows, including after a view clear. */
export function appendLogLines(buffer: LogBuffer, lines: readonly LogLine[]): LogBuffer {
  let cursor = buffer.cursor
  let bytes = buffer.bytes
  const rows = [...buffer.rows]
  for (const line of lines) {
    if (cursor !== undefined && line.seq <= cursor) continue
    cursor = line.seq
    if (line.replace_last) bytes -= rows.pop()?.bytes ?? 0
    const row = { ...line, bytes: encoder.encode(line.text).byteLength + 1 }
    rows.push(row)
    bytes += row.bytes
  }
  if (cursor === buffer.cursor) return buffer
  let trim = 0
  while (rows.length - trim > MAX_LOG_LINES || bytes > MAX_LOG_BYTES) {
    bytes -= rows[trim++].bytes
  }
  return { rows: rows.slice(trim), bytes, cursor }
}

interface LogStore extends LogBuffer {
  append: (lines: readonly LogLine[]) => void
  clear: () => void
  reset: () => void
}

export const useLogStore = create<LogStore>()((set) => ({
  ...emptyLogBuffer(),
  append: (lines) => set((state) => appendLogLines(state, lines)),
  clear: () => set((state) => emptyLogBuffer(state.cursor)),
  reset: () => set(emptyLogBuffer()),
}))
