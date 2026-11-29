import type { LogsResponse } from './contracts/LogsResponse'
import type { RuntimeStatus } from './contracts/RuntimeStatus'
import type { ServiceLink } from './contracts/ServiceLink'
import type { SystemInfo } from './contracts/SystemInfo'
import { request } from './http'

export type RuntimeAction = 'start' | 'stop' | 'restart'
export const logDownloadUrl = '/api/v1/logs/download'

export const getSystem = (signal: AbortSignal) => request<SystemInfo>('/api/v1/system', { signal })
export const getLinks = (signal: AbortSignal) => request<ServiceLink[]>('/api/v1/links', { signal })
export const getRuntime = (signal: AbortSignal) =>
  request<RuntimeStatus>('/api/v1/runtime', { signal })
export const requestRuntimeAction = (action: RuntimeAction) =>
  request<RuntimeStatus>(`/api/v1/runtime/${action}`, { method: 'POST' })

export function getLogs(after: number | undefined, signal: AbortSignal): Promise<LogsResponse> {
  const params = new URLSearchParams({ limit: '2000' })
  if (after !== undefined) params.set('after_seq', String(after))
  return request<LogsResponse>(`/api/v1/logs?${params}`, { signal })
}
