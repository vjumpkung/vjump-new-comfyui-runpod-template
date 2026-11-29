import { ApiError } from '@/shared/api/http'

export type SubmitFailure =
  { kind: 'busy' } | { kind: 'invalid'; rows: Map<number, string> } | { kind: 'other' }

/**
 * Sorts a failed `POST /api/v1/nodes/jobs`: 409 `busy`, or 422 `invalid` with the per-URL
 * messages the server gave for `urls[i]`.
 */
export function submitFailure(error: unknown): SubmitFailure {
  if (!(error instanceof ApiError)) return { kind: 'other' }
  if (error.status === 409 && error.code === 'busy') return { kind: 'busy' }
  if (error.status !== 422 || error.code !== 'invalid') return { kind: 'other' }
  const { details } = error
  const fields =
    details && typeof details === 'object' && !Array.isArray(details) ? details.fields : undefined
  const rows = new Map<number, string>()
  for (const entry of Array.isArray(fields) ? fields : []) {
    if (!entry || typeof entry !== 'object' || Array.isArray(entry)) continue
    const { field, message } = entry
    const row = typeof field === 'string' ? /^urls\[(\d+)\]$/.exec(field) : null
    if (row && typeof message === 'string') rows.set(Number(row[1]), message)
  }
  return { kind: 'invalid', rows }
}
