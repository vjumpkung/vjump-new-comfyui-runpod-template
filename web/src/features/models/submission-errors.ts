import type { ConflictPolicy } from '@/shared/api/contracts/ConflictPolicy'
import type { DownloadProvider } from '@/shared/api/contracts/DownloadProvider'
import type { TokenRequired } from '@/shared/api/contracts/TokenRequired'
import { ApiError } from '@/shared/api/http'

const conflictPolicies: ConflictPolicy[] = ['overwrite', 'keep_both', 'skip']

export function conflictChoices(error: unknown): ConflictPolicy[] | undefined {
  if (!(error instanceof ApiError) || error.status !== 409 || error.code !== 'name_conflict') return
  const { details } = error
  const offered =
    details && typeof details === 'object' && !Array.isArray(details) ? details.choices : undefined
  const choices = Array.isArray(offered)
    ? conflictPolicies.filter((choice) => offered.includes(choice))
    : []
  if (choices.length > 0) return choices
  return conflictPolicies
}

export function tokenRequired(
  error: unknown,
  fallbackProvider?: DownloadProvider,
): Pick<TokenRequired, 'provider' | 'reason' | 'job_id'> | undefined {
  if (!(error instanceof ApiError) || error.status !== 422 || error.code !== 'token_required')
    return
  const { details } = error
  const {
    provider = fallbackProvider,
    reason,
    job_id,
  } = details && typeof details === 'object' && !Array.isArray(details) ? details : {}
  if (provider !== 'civitai' && provider !== 'huggingface') return
  return {
    provider,
    reason: reason === 'rejected' ? 'rejected' : 'missing',
    job_id: typeof job_id === 'string' ? job_id : undefined,
  }
}
