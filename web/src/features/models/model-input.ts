import type { DownloadProvider } from '@/shared/api/contracts/DownloadProvider'
import type { ResourceItem } from '@/shared/api/contracts/ResourceItem'

export function downloadUrl(value: string): URL | undefined {
  try {
    const url = new URL(value)
    if ((url.protocol === 'https:' || url.protocol === 'http:') && !url.username && !url.password) {
      return url
    }
  } catch {
    return
  }
}

export function providerForUrl({ hostname, pathname }: URL): DownloadProvider {
  if (['civitai.com', 'civitai.green', 'civitai.red'].includes(hostname)) return 'civitai'
  if (['huggingface.co', 'hf.co'].includes(hostname)) return 'huggingface'
  if (
    ['drive.google.com', 'drive.usercontent.google.com'].includes(hostname) ||
    (hostname === 'docs.google.com' && pathname === '/uc')
  ) {
    return 'gdrive'
  }
  return 'direct'
}

export function parseResourceList(text: string): ResourceItem[] | undefined {
  let data: unknown
  try {
    data = JSON.parse(text)
  } catch {
    return
  }
  if (!Array.isArray(data) || data.length > 2000) return
  const items: ResourceItem[] = []
  for (const value of data as unknown[]) {
    if (!value || typeof value !== 'object') return
    const { name, url, type } = value as Record<string, unknown>
    if (typeof name !== 'string' || typeof url !== 'string' || typeof type !== 'string') return
    items.push({ name, url, type })
  }
  return items
}
