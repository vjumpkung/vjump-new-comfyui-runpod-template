import { afterEach, describe, expect, it, vi } from 'vitest'

import { pickJsonFile } from './browser-files'
import { copyText } from './clipboard'
import { formatBytes, formatNumber } from './format'

afterEach(() => vi.restoreAllMocks())

describe('clipboard capability', () => {
  it('uses the Clipboard API in a secure context', async () => {
    vi.stubGlobal('isSecureContext', true)
    const writeText = vi.fn().mockResolvedValue(undefined)
    vi.stubGlobal('navigator', { clipboard: { writeText } })
    await expect(copyText('https://example.test')).resolves.toBe(true)
    expect(writeText).toHaveBeenCalledWith('https://example.test')
  })

  it.each([false, true])('uses the textarea fallback (secure context: %s)', async (secure) => {
    vi.stubGlobal('isSecureContext', secure)
    vi.stubGlobal('navigator', {
      clipboard: { writeText: vi.fn().mockRejectedValue(new Error('denied')) },
    })
    const exec = vi.fn(() => {
      expect(document.querySelector('textarea')?.value).toBe('http://192.168.1.2:8188')
      return true
    })
    vi.stubGlobal('document', Object.assign(document, { execCommand: exec }))
    await expect(copyText('http://192.168.1.2:8188')).resolves.toBe(true)
    expect(exec).toHaveBeenCalledWith('copy')
    expect(document.querySelector('textarea')).toBeNull()
  })

  it('offers manual copy when both attempts fail', async () => {
    vi.stubGlobal('isSecureContext', false)
    vi.stubGlobal('navigator', {})
    Object.assign(document, {
      execCommand: () => {
        throw new Error('blocked')
      },
    })
    await expect(copyText('https://example.test')).resolves.toBe(false)
  })
})

describe('file picking and formatting', () => {
  it('selects a file only from a hidden JSON input and cleans it up on change', () => {
    vi.spyOn(HTMLInputElement.prototype, 'click').mockImplementation(() => {})
    const chosen = vi.fn()
    const file = new File(['{}'], 'file.json')
    pickJsonFile(chosen)
    const input = document.querySelector('input[type=file]')!
    expect(input.getAttribute('accept')).toBe('.json')
    expect(input.hasAttribute('hidden')).toBe(true)
    Object.defineProperty(input, 'files', { value: { item: () => file } })
    input.dispatchEvent(new Event('change'))
    expect(chosen).toHaveBeenCalledWith(file)
    expect(document.querySelector('input[type=file]')).toBeNull()
    pickJsonFile(chosen)
    document.querySelector('input[type=file]')!.dispatchEvent(new Event('cancel'))
    expect(chosen).toHaveBeenCalledOnce()
    expect(document.querySelector('input[type=file]')).toBeNull()
  })

  it('formats bytes and numbers', () => {
    expect(formatBytes(1610612736)).toBe('1.5 GiB')
    expect(formatBytes(0)).toBe('0 B')
    expect(formatNumber(8188)).toBe('8,188')
  })
})
