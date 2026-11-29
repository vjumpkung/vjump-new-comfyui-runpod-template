import type { ModelFile } from './contracts/ModelFile'
import type { OutputPage } from './contracts/OutputPage'
import type { RenameModelRequest } from './contracts/RenameModelRequest'
import { request } from './http'

const outputs = '/api/v1/outputs'
const library = '/api/v1/library'

export const outputsZipUrl = `${outputs}/zip`
export const outputFileUrl = (path: string) => `${outputs}/file?${new URLSearchParams({ path })}`
export const outputThumbUrl = (path: string) => `${outputs}/thumb?${new URLSearchParams({ path })}`

export function listOutputs(page: number, signal: AbortSignal) {
  return request<OutputPage>(`${outputs}?page=${page}`, { signal })
}

export function deleteOutput(path: string) {
  return request<void>(`${outputs}?${new URLSearchParams({ path })}`, { method: 'DELETE' })
}

export function listModels(category: string, signal: AbortSignal) {
  return request<ModelFile[]>(`${library}?${new URLSearchParams({ category })}`, { signal })
}

export function deleteModel(category: string, name: string) {
  return request<void>(`${library}?${new URLSearchParams({ category, name })}`, {
    method: 'DELETE',
  })
}

export function renameModel(body: RenameModelRequest) {
  return request<ModelFile>(`${library}/rename`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(body),
  })
}
