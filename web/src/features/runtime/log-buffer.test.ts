import { describe, expect, it } from 'vitest'

import type { LogLine } from '@/shared/api/contracts/LogLine'

import {
  appendLogLines,
  emptyLogBuffer,
  MAX_LOG_BYTES,
  MAX_LOG_LINES,
  useLogStore,
} from './log-buffer'

function line(seq: number, text = String(seq), replace_last = false): LogLine {
  return { seq, text, replace_last, ts_ms: seq }
}

describe('log buffer', () => {
  it('replaces carriage-return updates and rejects replayed sequences', () => {
    const first = appendLogLines(emptyLogBuffer(), [line(1, 'first'), line(2, 'progress 10%')])
    const result = appendLogLines(first, [
      line(2, 'duplicate'),
      line(3, 'progress 90%', true),
      line(4, 'done'),
    ])
    expect(result.rows.map((row) => row.text)).toEqual(['first', 'progress 90%', 'done'])
    expect(appendLogLines(result, [line(2)])).toBe(result)
  })

  it('retains at most ten thousand lines or four MiB of UTF-8', () => {
    const count = appendLogLines(
      emptyLogBuffer(),
      Array.from({ length: MAX_LOG_LINES + 10 }, (_, index) => line(index + 1)),
    )
    expect(count.rows).toHaveLength(MAX_LOG_LINES)
    expect(count.rows[0].seq).toBe(11)
    const utf8 = 'é'.repeat(MAX_LOG_BYTES / 4)
    const bytes = appendLogLines(emptyLogBuffer(), [line(1, utf8), line(2, utf8), line(3, 'tail')])
    expect(bytes.rows.map((row) => row.seq)).toEqual([2, 3])
    expect(bytes.bytes).toBeLessThanOrEqual(MAX_LOG_BYTES)
  })

  it('clears the view and keeps the cursor for subsequent catch-up', () => {
    const store = useLogStore.getState()
    store.reset()
    store.append([line(1)])
    store.clear()
    store.append([line(1), line(2, 'fresh', true)])
    expect(useLogStore.getState().rows.map((row) => row.text)).toEqual(['fresh'])
    expect(useLogStore.getState().cursor).toBe(2)
    store.reset()
  })
})
