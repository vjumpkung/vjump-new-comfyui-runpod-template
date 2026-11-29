import { describe, expect, it } from 'vitest'

import type { ServiceLink } from '@/shared/api/contracts/ServiceLink'

import { serviceUrl } from './service-url'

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
