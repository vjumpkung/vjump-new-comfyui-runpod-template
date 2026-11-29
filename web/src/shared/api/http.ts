import type { ErrorEnvelope } from './contracts/ErrorEnvelope'
import type { HealthResponse } from './contracts/HealthResponse'
import type { JsonValue } from './contracts/serde_json/JsonValue'

/**
 * Every failed API call: a v1 error envelope (`code` from the server), a transport failure
 * (`network`, status 0) or an unreadable body (`internal`).
 */
export class ApiError extends Error {
  readonly status: number
  readonly code: string
  readonly details: JsonValue | undefined

  constructor(status: number, code: string, message: string, details?: JsonValue) {
    super(message)
    this.name = 'ApiError'
    this.status = status
    this.code = code
    this.details = details
  }
}

async function toApiError(response: Response): Promise<ApiError> {
  try {
    const body = (await response.json()) as Partial<ErrorEnvelope> | null
    const error = body?.error
    if (error && typeof error.code === 'string' && typeof error.message === 'string') {
      return new ApiError(response.status, error.code, error.message, error.details)
    }
  } catch {
    // Not JSON: fall through to the generic error.
  }
  return new ApiError(response.status, 'internal', `The server answered ${response.status}.`)
}

/** Calls the manager and returns the parsed JSON body as `T`, or throws an `ApiError`. */
export async function request<T>(path: string, init: RequestInit = {}): Promise<T> {
  const headers = new Headers(init.headers)
  if (!headers.has('Accept')) headers.set('Accept', 'application/json')

  let response: Response
  try {
    response = await fetch(path, { ...init, headers })
  } catch {
    throw new ApiError(0, 'network', 'The server could not be reached.')
  }
  if (!response.ok) throw await toApiError(response)
  if (response.status === 204) return undefined as T
  try {
    return (await response.json()) as T
  } catch {
    throw new ApiError(response.status, 'internal', 'The server sent an unreadable response.')
  }
}

/** `GET /api/v1/health`. */
export function getHealth(): Promise<HealthResponse> {
  return request<HealthResponse>('/api/v1/health')
}
