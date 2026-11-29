import type { CredentialKind } from './contracts/CredentialKind'
import type { CredentialRequest } from './contracts/CredentialRequest'
import type { CredentialTestResponse } from './contracts/CredentialTestResponse'
import type { SettingsResponse } from './contracts/SettingsResponse'
import { request } from './http'

const settings = '/api/v1/settings'

export const getSettings = (signal: AbortSignal) => request<SettingsResponse>(settings, { signal })
export const saveCredential = (kind: CredentialKind, body: CredentialRequest) =>
  request<void>(`${settings}/credentials/${kind}`, {
    method: 'PUT',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(body),
  })
export const clearCredential = (kind: CredentialKind) =>
  request<void>(`${settings}/credentials/${kind}`, { method: 'DELETE' })
export function testCredential(kind: CredentialKind) {
  return request<CredentialTestResponse>(`${settings}/credentials/${kind}/test`, { method: 'POST' })
}
