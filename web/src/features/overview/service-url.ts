import type { ServiceLink } from '@/shared/api/contracts/ServiceLink'

/** Absolute overrides and provider/tunnel links win on the server. */
export function serviceUrl(link: ServiceLink, pageHref: string): string | undefined {
  try {
    if (link.kind === 'absolute' && !link.url) return undefined
    const url = new URL(link.kind === 'absolute' ? (link.url ?? '') : pageHref)
    if (url.protocol !== 'http:' && url.protocol !== 'https:') return undefined
    if (link.kind === 'same_host') {
      url.port = String(link.port)
      url.pathname = '/'
      url.search = ''
      url.hash = ''
    }
    url.username = ''
    url.password = ''
    return url.href
  } catch {
    return undefined
  }
}
