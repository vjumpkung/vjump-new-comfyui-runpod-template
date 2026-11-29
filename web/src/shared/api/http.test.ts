import { afterEach, describe, expect, it, vi } from 'vitest'

import { ApiError, getHealth, request } from './http'

function stubFetch(response: Response | Error) {
  const fetchMock = vi.fn(() =>
    response instanceof Error ? Promise.reject(response) : Promise.resolve(response),
  )
  vi.stubGlobal('fetch', fetchMock)
  return fetchMock
}

function json(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { 'Content-Type': 'application/json' },
  })
}

async function failure(promise: Promise<unknown>): Promise<ApiError> {
  try {
    await promise
  } catch (error) {
    expect(error).toBeInstanceOf(ApiError)
    return error as ApiError
  }
  throw new Error('expected the request to fail')
}

afterEach(() => {
  vi.unstubAllGlobals()
})

describe('request', () => {
  it('returns the parsed body and asks for JSON', async () => {
    const fetchMock = stubFetch(json({ status: 'ok', version: '0.1.0', commit: 'abc' }))
    await expect(getHealth()).resolves.toEqual({ status: 'ok', version: '0.1.0', commit: 'abc' })

    const [path, init] = fetchMock.mock.calls[0] as unknown as [string, RequestInit]
    expect(path).toBe('/api/v1/health')
    expect(new Headers(init.headers).get('Accept')).toBe('application/json')
  })

  it('keeps a caller-supplied Accept header', async () => {
    const fetchMock = stubFetch(json({}))
    await request('/x', { headers: { Accept: 'text/plain' } })
    const [, init] = fetchMock.mock.calls[0] as unknown as [string, RequestInit]
    expect(new Headers(init.headers).get('Accept')).toBe('text/plain')
  })

  it('returns undefined for 204', async () => {
    stubFetch(new Response(null, { status: 204 }))
    await expect(request('/x')).resolves.toBeUndefined()
  })

  it('maps a v1 error envelope to an ApiError with the server code', async () => {
    stubFetch(
      json({ error: { code: 'token_required', message: 'Token needed.', details: { a: 1 } } }, 422),
    )
    const error = await failure(request('/x'))
    expect(error).toMatchObject({
      status: 422,
      code: 'token_required',
      message: 'Token needed.',
      details: { a: 1 },
    })
  })

  it('maps a non-JSON error body to code internal', async () => {
    stubFetch(new Response('<html>bad gateway</html>', { status: 502 }))
    const error = await failure(request('/x'))
    expect(error).toMatchObject({ status: 502, code: 'internal' })
  })

  it('maps JSON without an error envelope to code internal', async () => {
    stubFetch(json({ oops: true }, 500))
    const error = await failure(request('/x'))
    expect(error).toMatchObject({ status: 500, code: 'internal' })
  })

  it('maps a network failure to code network', async () => {
    stubFetch(new TypeError('Failed to fetch'))
    const error = await failure(request('/x'))
    expect(error).toMatchObject({ status: 0, code: 'network' })
  })

  it('maps an unreadable success body to code internal', async () => {
    stubFetch(new Response('not json', { status: 200 }))
    const error = await failure(request('/x'))
    expect(error).toMatchObject({ status: 200, code: 'internal' })
  })
})
