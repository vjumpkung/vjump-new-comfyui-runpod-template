import type { BandwidthRequest } from './contracts/BandwidthRequest'
import { request } from './http'

export const diagnosticsUrl = '/api/v1/diagnostics'

export function logout() {
  return request<void>('/api/v1/auth/logout', { method: 'POST' })
}

export function setBandwidthLimit(bandwidth_limit_bps: number) {
  return request<void>('/api/v1/settings/bandwidth', {
    method: 'PUT',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ bandwidth_limit_bps } satisfies BandwidthRequest),
  })
}
