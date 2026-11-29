import { describe, expect, it } from 'vitest'

import type { NodeItemSummary } from '@/shared/api/contracts/NodeItemSummary'
import type { NodeJobSummary } from '@/shared/api/contracts/NodeJobSummary'
import { ApiError } from '@/shared/api/http'
import { formatDateTime } from '@/shared/lib/format'

import {
  dependencyLabel,
  isItemFinished,
  isJobActive,
  itemChip,
  itemTitle,
  jobChip,
  jobProgress,
  jobResult,
} from './node-model'
import { submitFailure } from './submit-failure'

const item = (overrides: Partial<NodeItemSummary> = {}): NodeItemSummary => ({
  index: 0,
  url: 'https://github.com/o/r',
  repository: 'r',
  status: 'queued',
  dependency_method: null,
  message: '',
  ...overrides,
})

describe('custom node job model', () => {
  it('counts finished items for the Installing x/y label', () => {
    const job: NodeJobSummary = {
      job_id: 'a',
      status: 'running',
      message: '',
      restarted: false,
      created_at: 1,
      results: [
        item({ status: 'installed' }),
        item({ status: 'already_installed' }),
        item({ status: 'failed' }),
        item({ status: 'installing' }),
        item({ status: 'queued' }),
      ],
    }
    expect(jobProgress(job)).toEqual({ done: 3, total: 5 })
    expect(isItemFinished('installing')).toBe(false)
    expect(isJobActive('queued') && isJobActive('running')).toBe(true)
    expect(isJobActive('partial') || isJobActive('completed') || isJobActive('failed')).toBe(false)
  })

  it('names rows and dependency methods', () => {
    expect(itemTitle(item())).toBe('r')
    expect(itemTitle(item({ repository: null, url: 'bad' }))).toBe('bad')
    expect(dependencyLabel(null)).toBe('–')
    expect(dependencyLabel('none')).toBe('None')
    expect(dependencyLabel('install.py')).toBe('install.py')
    expect(dependencyLabel('requirements.txt')).toBe('requirements.txt')
  })

  it('picks a chip per status', () => {
    expect(
      ['failed', 'installed', 'already_installed', 'installing', 'queued'].map((s) =>
        itemChip(s as NodeItemSummary['status']),
      ),
    ).toEqual(['destructive', 'secondary', 'secondary', 'default', 'outline'])
    expect(jobChip('failed')).toBe('destructive')
    expect(jobChip('completed')).toBe('secondary')
    expect(jobChip('running')).toBe('default')
    expect(jobChip('partial')).toBe('outline')
  })

  it('maps a finished job to a success, warning or error toast', () => {
    expect(jobResult('queued', false)).toBeUndefined()
    expect(jobResult('running', true)).toBeUndefined()
    expect(jobResult('completed', false)).toEqual({
      level: 'success',
      title: 'Custom nodes installed.',
      description: undefined,
    })
    expect(jobResult('partial', true)).toEqual({
      level: 'warning',
      title: 'Some custom nodes could not be installed.',
      description: 'ComfyUI restarted',
    })
    expect(jobResult('failed', false)?.level).toBe('error')
  })

  it('formats the job time with the medium date and short time style', () => {
    expect(formatDateTime(Date.UTC(2025, 5, 15, 12, 0))).toMatch(/^Jun 1[56], 2025/)
  })
})

describe('custom node submit failures', () => {
  const invalid = (details: unknown) =>
    new ApiError(422, 'invalid', 'invalid', details as ConstructorParameters<typeof ApiError>[3])

  it('recognizes the busy conflict', () => {
    expect(submitFailure(new ApiError(409, 'busy', 'busy'))).toEqual({ kind: 'busy' })
  })

  it('maps urls[i] field messages to row indexes and ignores other fields', () => {
    const failure = submitFailure(
      invalid({
        fields: [
          { field: 'urls[0]', message: 'Repository URL must use HTTPS.' },
          { field: 'urls[12]', message: 'Already listed.' },
          { field: 'urls', message: 'Too many.' },
          { field: 'urls[x]', message: 'ignored' },
          { field: 'urls[1]' },
          'text',
          null,
        ],
      }),
    )
    expect(failure).toEqual({
      kind: 'invalid',
      rows: new Map([
        [0, 'Repository URL must use HTTPS.'],
        [12, 'Already listed.'],
      ]),
    })
  })

  it('keeps an invalid failure without usable details empty', () => {
    expect(submitFailure(invalid(undefined))).toEqual({ kind: 'invalid', rows: new Map() })
    expect(submitFailure(invalid({ fields: 'x' }))).toEqual({ kind: 'invalid', rows: new Map() })
    expect(submitFailure(invalid(['x']))).toEqual({ kind: 'invalid', rows: new Map() })
  })

  it('treats everything else as other', () => {
    expect(submitFailure(new ApiError(0, 'network', 'down'))).toEqual({ kind: 'other' })
    expect(submitFailure(new ApiError(409, 'name_conflict', 'x'))).toEqual({ kind: 'other' })
    expect(submitFailure(new Error('x'))).toEqual({ kind: 'other' })
  })
})
