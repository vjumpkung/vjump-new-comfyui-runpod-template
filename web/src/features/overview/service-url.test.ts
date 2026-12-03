import { describe, expect, it } from 'vitest'

import type { ServiceLink } from '@/shared/api/contracts/ServiceLink'

import { comfyOpenUrl, serviceUrl } from './service-url'

const comfy: ServiceLink = { service: 'comfyui', label: 'ComfyUI', port: 8188, kind: 'same_host' }

describe('service links', () => {
  it('uses the page host and service port on plain HTTP LAN and IPv6', () => {
    expect(serviceUrl(comfy, 'http://192.168.1.5:8000/app?secret=1#main')).toBe(
      'http://192.168.1.5:8188/',
    )
    expect(serviceUrl(comfy, 'http://[::1]:8000/')).toBe('http://[::1]:8188/')
  })

  it.each([
    'https://pod-8188.proxy.runpod.net/',
    'https://foo.trycloudflare.com/',
    'http://192.0.2.1:30010/',
  ])('keeps the provider or tunnel origin %s', (url) => {
    expect(serviceUrl({ ...comfy, kind: 'absolute', url }, 'http://localhost:8000/')).toBe(url)
  })

  it('rejects malformed and non-web targets', () => {
    expect(serviceUrl({ ...comfy, kind: 'absolute' }, 'https://example.test')).toBeUndefined()
    expect(
      serviceUrl({ ...comfy, kind: 'absolute', url: 'javascript:void(0)' }, ''),
    ).toBeUndefined()
    expect(serviceUrl(comfy, 'invalid')).toBeUndefined()
  })
})

describe('comfyOpenUrl', () => {
  const tunnel = (port: number, url: string): ServiceLink => ({
    service: 'tunnel',
    label: `Cloudflare tunnel (${port})`,
    port,
    kind: 'absolute',
    url,
  })

  it('opens the absolute ComfyUI link, such as the RunPod proxy', () => {
    const proxy = 'https://pod-8188.proxy.runpod.net/'
    expect(
      comfyOpenUrl(
        [{ ...comfy, kind: 'absolute', url: proxy }],
        'runpod',
        'http://localhost:8000/',
      ),
    ).toBe(proxy)
  })

  it('uses the page host for a same-host link outside VastAI', () => {
    expect(comfyOpenUrl([comfy], 'local', 'http://192.168.1.5:8000/')).toBe(
      'http://192.168.1.5:8188/',
    )
  })

  it('opens the VastAI public IP link and ignores the tunnel', () => {
    const links: ServiceLink[] = [
      { ...comfy, kind: 'absolute', url: 'http://203.0.113.3:28188' },
      tunnel(8188, 'https://comfy.trycloudflare.com/'),
    ]
    expect(comfyOpenUrl(links, 'vast', 'http://localhost:8000/')).toBe('http://203.0.113.3:28188/')
  })

  it('falls back to the ComfyUI-port tunnel on VastAI for a same-host link', () => {
    const links: ServiceLink[] = [
      comfy,
      tunnel(8888, 'https://jupyter.trycloudflare.com/'),
      tunnel(8188, 'https://comfy.trycloudflare.com/'),
    ]
    expect(comfyOpenUrl(links, 'vast', 'http://localhost:8000/')).toBe(
      'https://comfy.trycloudflare.com/',
    )
  })

  it('has no VastAI target without a ComfyUI-port tunnel', () => {
    const links: ServiceLink[] = [comfy, tunnel(8888, 'https://jupyter.trycloudflare.com/')]
    expect(comfyOpenUrl(links, 'vast', 'http://localhost:8000/')).toBeUndefined()
  })

  it('has no target without a ComfyUI link', () => {
    expect(
      comfyOpenUrl([tunnel(8188, 'https://comfy.trycloudflare.com/')], 'vast', 'http://x/'),
    ).toBeUndefined()
  })
})
