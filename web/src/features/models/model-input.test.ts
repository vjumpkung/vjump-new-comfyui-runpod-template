import { describe, expect, it, vi } from 'vitest'

import { ApiError } from '@/shared/api/http'

import { downloadUrl, parseResourceList, providerForUrl } from './model-input'
import { availableActions, formatEta } from './queue-model'
import { conflictChoices, tokenRequired } from './submission-errors'
import { enqueueTokenPrompt, useTokenPrompts } from './token-prompts'

describe('models inputs and queue formatting', () => {
  it.each([
    ['https://civitai.red/models/1', 'civitai'],
    ['http://hf.co/owner/repo', 'huggingface'],
    ['https://docs.google.com/uc?id=1', 'gdrive'],
    ['https://drive.usercontent.google.com/download', 'gdrive'],
    ['https://docs.google.com/document/d/1', 'direct'],
    ['https://huggingface.co.example.test/file', 'direct'],
  ])('recognizes the provider for %s', (raw, provider) => {
    expect(providerForUrl(downloadUrl(raw)!)).toBe(provider)
  })

  it.each(['not a url', 'ftp://example.test/file', 'https://secret@example.test/file'])(
    'rejects an unsupported URL %s',
    (raw) => expect(downloadUrl(raw)).toBeUndefined(),
  )

  it('reads legacy JSON arrays with the wire type field', () => {
    const item = { name: 'Test', type: 'clip', url: 'https://example.test/model' }
    expect(parseResourceList(JSON.stringify([item]))).toEqual([item])
    expect(parseResourceList('[]')).toEqual([])
    for (const input of [
      'invalid',
      '{}',
      '[null]',
      '[{"name":"Test"}]',
      JSON.stringify(Array(2001).fill(item)),
    ]) {
      expect(parseResourceList(input)).toBeUndefined()
    }
  })

  it('formats ETA and guards terminal and verifying controls', () => {
    expect(formatEta(60.01)).toBe('1:01')
    expect(formatEta(3601)).toBe('1:00:01')
    expect(availableActions('completed')).toEqual(['remove'])
    expect(availableActions('verifying')).toEqual([])
    expect(availableActions('paused')).toEqual(['resume', 'cancel'])
  })
})

describe('download prompts', () => {
  it('reads conflict options and token demands from v1 errors', () => {
    const conflict = new ApiError(409, 'name_conflict', 'Conflict', {
      choices: ['skip', 'overwrite', 'unknown'],
    })
    expect(conflictChoices(conflict)).toEqual(['overwrite', 'skip'])
    expect(conflictChoices(new ApiError(409, 'name_conflict', 'Conflict'))).toEqual([
      'overwrite',
      'keep_both',
      'skip',
    ])
    expect(conflictChoices(new Error())).toBeUndefined()
    const token = new ApiError(422, 'token_required', 'Token required', {
      provider: 'huggingface',
      reason: 'rejected',
      job_id: 'job',
    })
    expect(tokenRequired(token)).toEqual({
      provider: 'huggingface',
      reason: 'rejected',
      job_id: 'job',
    })
    const noDetails = new ApiError(422, 'token_required', 'Token required')
    expect(tokenRequired(noDetails, 'civitai')).toEqual({ provider: 'civitai', reason: 'missing' })
    expect(tokenRequired(noDetails, 'direct')).toBeUndefined()
    expect(tokenRequired(conflict)).toBeUndefined()
  })

  it('queues one prompt per provider and retries each affected job once', () => {
    const civitai = { provider: 'civitai', reason: 'missing' } as const
    const hf = { provider: 'huggingface', reason: 'missing' } as const
    const first = { key: 'one', run: vi.fn().mockResolvedValue(undefined) }
    const second = { key: 'two', run: vi.fn().mockResolvedValue(undefined) }
    const prompts = enqueueTokenPrompt([], civitai)
    const { enqueue, dismiss } = useTokenPrompts.getState()
    useTokenPrompts.setState({ prompts })
    enqueue(hf, first)
    enqueue(civitai, first)
    enqueue({ ...civitai, reason: 'rejected' }, first)
    enqueue(civitai, second)
    expect(
      useTokenPrompts.getState().prompts.map(({ provider, reason }) => [provider, reason]),
    ).toEqual([
      ['civitai', 'rejected'],
      ['huggingface', 'missing'],
    ])
    expect(dismiss('civitai')).toEqual([first, second])
    expect(dismiss('huggingface')).toEqual([first])
    expect(dismiss('huggingface')).toEqual([])
  })
})
