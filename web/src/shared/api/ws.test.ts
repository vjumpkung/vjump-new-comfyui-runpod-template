import { afterEach, describe, expect, it, vi } from 'vitest'

import { connectWs, parseFrame, reconnectDelay, wsUrl } from './ws'

class FakeWebSocket extends EventTarget {
  static instances: FakeWebSocket[] = []
  readonly url: string
  closed = false

  constructor(url: string) {
    super()
    this.url = url
    FakeWebSocket.instances.push(this)
  }

  close() {
    this.closed = true
    this.dispatchEvent(new Event('close'))
  }

  receive(data: unknown) {
    this.dispatchEvent(new MessageEvent('message', { data }))
  }
}

const hello = (seq: number) =>
  JSON.stringify({
    type: 'hello',
    seq,
    data: {
      server_version: '1',
      auth_enabled: false,
      log_next_seq: 1,
      runtime: { state: 'stopped', since_ms: 1 },
    },
  })

afterEach(() => {
  FakeWebSocket.instances = []
  vi.useRealTimers()
  vi.restoreAllMocks()
})

describe('WS transport', () => {
  it('uses the page origin for LAN HTTP and provider HTTPS', () => {
    expect(wsUrl({ protocol: 'http:', host: '192.168.1.5:8000' })).toBe(
      'ws://192.168.1.5:8000/api/v1/ws',
    )
    expect(wsUrl({ protocol: 'https:', host: 'pod-8000.proxy.runpod.net' })).toBe(
      'wss://pod-8000.proxy.runpod.net/api/v1/ws',
    )
  })

  it('preserves the sequence of unknown future events', () => {
    expect(parseFrame('{"type":"future.event","seq":7,"data":{}}')).toEqual({ seq: 7, frame: null })
  })

  it.each([
    new ArrayBuffer(1),
    '{not json',
    '"text"',
    'null',
    '{"seq":1,"data":{}}',
    '{"type":"a","seq":"1","data":{}}',
    '{"type":"a","seq":-1,"data":{}}',
    '{"type":"a","seq":1,"data":null}',
  ])('rejects malformed frames (%j)', (raw) => expect(parseFrame(raw)).toBeNull())

  it('requires hello, ignores duplicates, and detects sequence gaps before delivery', () => {
    vi.stubGlobal('WebSocket', FakeWebSocket)
    const events: (number | 'gap')[] = []
    const connection = connectWs({
      onFrame: (frame) => events.push(frame.seq),
      onGap: () => events.push('gap'),
      onDisconnect: vi.fn(),
    })
    const socket = FakeWebSocket.instances[0]
    expect(socket.url).toBe(wsUrl(window.location))
    socket.receive('{"type":"runtime.status","seq":1,"data":{}}')
    socket.receive(hello(1))
    socket.receive(hello(1))
    socket.receive('{"type":"future.event","seq":2,"data":{}}')
    socket.receive('garbage')
    socket.receive('{"type":"runtime.status","seq":4,"data":{}}')
    socket.receive('{"type":"runtime.status","seq":3,"data":{}}')
    expect(events).toEqual([1, 'gap', 4])
    connection.close()
    expect(socket.closed).toBe(true)
  })

  it('retries exponentially and resets after thirty seconds connected', () => {
    vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout', 'performance'] })
    vi.spyOn(Math, 'random').mockReturnValue(0.5)
    vi.stubGlobal('WebSocket', FakeWebSocket)
    const onFrame = vi.fn()
    const onDisconnect = vi.fn()
    const connection = connectWs({ onFrame, onGap: vi.fn(), onDisconnect })
    FakeWebSocket.instances[0].close()
    vi.advanceTimersByTime(299)
    expect(FakeWebSocket.instances).toHaveLength(1)
    vi.advanceTimersByTime(1)
    FakeWebSocket.instances[1].close()
    vi.advanceTimersByTime(600)
    FakeWebSocket.instances[2].receive(hello(1))
    vi.advanceTimersByTime(30_000)
    FakeWebSocket.instances[2].close()
    vi.advanceTimersByTime(300)
    expect(FakeWebSocket.instances).toHaveLength(4)
    FakeWebSocket.instances[3].receive(hello(1))
    expect(onFrame).toHaveBeenCalledTimes(2)
    expect(onDisconnect).toHaveBeenCalledTimes(3)
    connection.close()
    vi.advanceTimersByTime(20_000)
    expect(FakeWebSocket.instances).toHaveLength(4)
  })

  it('uses bounded jitter and retries even if the constructor fails', () => {
    expect(reconnectDelay(0, 0)).toBe(240)
    expect(reconnectDelay(2, 1)).toBe(1440)
    expect(reconnectDelay(100, 0.5)).toBe(10_000)
    vi.useFakeTimers()
    vi.stubGlobal(
      'WebSocket',
      class {
        constructor() {
          throw new Error('offline')
        }
      },
    )
    const onDisconnect = vi.fn()
    const connection = connectWs({ onFrame: vi.fn(), onGap: vi.fn(), onDisconnect })
    expect(onDisconnect).toHaveBeenCalledOnce()
    vi.stubGlobal('WebSocket', FakeWebSocket)
    vi.advanceTimersByTime(360)
    expect(FakeWebSocket.instances).toHaveLength(1)
    connection.close()
  })
})
