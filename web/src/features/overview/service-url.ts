import type { ServiceLink } from '@/shared/api/contracts/ServiceLink'
import type { SystemPlatform } from '@/shared/api/contracts/SystemPlatform'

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

export function comfyOpenUrl(
  links: ServiceLink[],
  platform: SystemPlatform,
  pageHref: string,
): string | undefined {
  const comfy = links.find((link) => link.service === 'comfyui')
  if (!comfy) return undefined
  const target =
    comfy.kind === 'absolute' || platform !== 'vast'
      ? comfy
      : links.find((link) => link.service === 'tunnel' && link.port === comfy.port)
  return target && serviceUrl(target, pageHref)
}
