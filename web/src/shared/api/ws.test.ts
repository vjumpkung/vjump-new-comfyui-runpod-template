import { afterEach, describe, expect, it, vi } from 'vitest'

import { connectWs, parseFrame, wsUrl } from './ws'

class FakeWebSocket {
  static instances: FakeWebSocket[] = []

  readonly url: string
  closed = false
  private readonly listeners = new Map<string, (event: MessageEvent<unknown>) => void>()

  constructor(url: string) {
    this.url = url
    FakeWebSocket.instances.push(this)
  }

  addEventListener(type: string, listener: (event: MessageEvent<unknown>) => void) {
    this.listeners.set(type, listener)
  }

  close() {
    this.closed = true
  }

  receive(data: unknown) {
    this.listeners.get('message')?.({ data } as MessageEvent<unknown>)
  }
}

afterEach(() => {
  FakeWebSocket.instances = []
  vi.unstubAllGlobals()
})

describe('wsUrl', () => {
  it('uses ws: on http and wss: on https', () => {
    expect(wsUrl({ protocol: 'http:', host: '192.168.1.5:8000' })).toBe(
      'ws://192.168.1.5:8000/api/v1/ws',
    )
    expect(wsUrl({ protocol: 'https:', host: 'pod-8000.proxy.runpod.net' })).toBe(
      'wss://pod-8000.proxy.runpod.net/api/v1/ws',
    )
  })
})

describe('parseFrame', () => {
  it('parses a {type, seq, data} frame', () => {
    expect(parseFrame('{"type":"log.line","seq":7,"data":{"line":"x"}}')).toEqual({
      type: 'log.line',
      seq: 7,
      data: { line: 'x' },
    })
  })

  it.each([
    ['binary data', new ArrayBuffer(1)],
    ['invalid JSON', '{not json'],
    ['a JSON string', '"text"'],
    ['null', 'null'],
    ['a missing type', '{"seq":1,"data":null}'],
    ['a non-numeric seq', '{"type":"a","seq":"1","data":null}'],
  ])('rejects %s', (_name, raw) => {
    expect(parseFrame(raw)).toBeNull()
  })
})

describe('connectWs', () => {
  it('connects to the page origin, forwards good frames and closes', () => {
    vi.stubGlobal('WebSocket', FakeWebSocket)
    const frames: unknown[] = []

    const connection = connectWs((frame) => frames.push(frame))
    const socket = FakeWebSocket.instances[0]
    expect(socket.url).toBe(wsUrl(window.location))

    socket.receive('{"type":"runtime.status","seq":1,"data":{}}')
    socket.receive('garbage')
    expect(frames).toEqual([{ type: 'runtime.status', seq: 1, data: {} }])

    connection.close()
    expect(socket.closed).toBe(true)
  })
})
