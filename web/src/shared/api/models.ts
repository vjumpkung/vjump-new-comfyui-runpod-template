import type { BatchResponse } from './contracts/BatchResponse'
import type { CatalogSnapshot } from './contracts/CatalogSnapshot'
import type { DownloadJob } from './contracts/DownloadJob'
import type { DownloadRequest } from './contracts/DownloadRequest'
import type { DownloadResponse } from './contracts/DownloadResponse'
import type { ImportRequest } from './contracts/ImportRequest'
import type { ModelCategory } from './contracts/ModelCategory'
import type { PackPreview } from './contracts/PackPreview'
import type { PacksRequest } from './contracts/PacksRequest'
import { request } from './http'

const catalog = '/api/v1/catalog'
const downloads = '/api/v1/downloads'

export type DownloadAction = 'pause' | 'resume' | 'cancel' | 'retry' | 'remove'
export const downloadExportUrl = `${downloads}/export`

export const getCatalog = (signal: AbortSignal) => request<CatalogSnapshot>(catalog, { signal })
export const refreshCatalog = () =>
  request<CatalogSnapshot>(`${catalog}/refresh`, { method: 'POST' })
export const getPackPreview = (id: string, signal: AbortSignal) =>
  request<PackPreview>(`${catalog}/packs/${encodeURIComponent(id)}`, { signal })
export const getCategories = (signal: AbortSignal) =>
  request<ModelCategory[]>('/api/v1/categories', { signal })
export const getDownloads = (signal: AbortSignal) => request<DownloadJob[]>(downloads, { signal })

const postJson = (body: DownloadRequest | PacksRequest | ImportRequest): RequestInit => ({
  method: 'POST',
  headers: { 'Content-Type': 'application/json' },
  body: JSON.stringify(body),
})

export const createDownload = (body: DownloadRequest) =>
  request<DownloadResponse>(downloads, postJson(body))
export const queuePacks = (body: PacksRequest) =>
  request<BatchResponse>(`${downloads}/packs`, postJson(body))
export const importDownloads = (body: ImportRequest) =>
  request<BatchResponse>(`${downloads}/import`, postJson(body))

export function requestDownloadAction(id: string, action: DownloadAction) {
  const path = `${downloads}/${encodeURIComponent(id)}`
  return action === 'remove'
    ? request<void>(path, { method: 'DELETE' })
    : request<DownloadJob>(`${path}/${action}`, { method: 'POST' })
}
