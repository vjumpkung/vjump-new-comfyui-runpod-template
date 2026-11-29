import type { DependencyMethod } from '@/shared/api/contracts/DependencyMethod'
import type { NodeItemStatus } from '@/shared/api/contracts/NodeItemStatus'
import type { NodeItemSummary } from '@/shared/api/contracts/NodeItemSummary'
import type { NodeJobStatus } from '@/shared/api/contracts/NodeJobStatus'
import type { NodeJobSummary } from '@/shared/api/contracts/NodeJobSummary'
import { t } from '@/shared/i18n/t'

/** Log lines kept per item (FR-FE-NOD-2). */
export const MAX_NODE_LOG_LINES = 200

export function isJobActive(status: NodeJobStatus): boolean {
  return status === 'queued' || status === 'running'
}

export function isItemFinished(status: NodeItemStatus): boolean {
  return status === 'installed' || status === 'already_installed' || status === 'failed'
}

/** Items in a terminal state out of all items, for the `Installing x/y…` label. */
export function jobProgress(job: NodeJobSummary): { done: number; total: number } {
  return {
    done: job.results.filter((item) => isItemFinished(item.status)).length,
    total: job.results.length,
  }
}

export function itemTitle(item: NodeItemSummary): string {
  return item.repository ?? item.url
}

export function dependencyLabel(method: DependencyMethod | null): string {
  if (method === null) return t('nodes.dependency.unset')
  return method === 'none' ? t('nodes.dependency.none') : method
}

export type ChipVariant = 'default' | 'secondary' | 'destructive' | 'outline'

export function itemChip(status: NodeItemStatus): ChipVariant {
  if (status === 'failed') return 'destructive'
  if (status === 'installed' || status === 'already_installed') return 'secondary'
  return status === 'installing' ? 'default' : 'outline'
}

export function jobChip(status: NodeJobStatus): ChipVariant {
  if (status === 'failed') return 'destructive'
  if (status === 'completed') return 'secondary'
  return status === 'running' ? 'default' : 'outline'
}

const toastLevels = { completed: 'success', partial: 'warning', failed: 'error' } as const

/** The toast for a finished job: success, warning (partial) or error, plus a restart note. */
export function jobResult(
  status: NodeJobStatus,
  restarted: boolean,
): { level: 'success' | 'warning' | 'error'; title: string; description?: string } | undefined {
  if (status === 'queued' || status === 'running') return undefined
  return {
    level: toastLevels[status],
    title: t(`nodes.toast.${status}`),
    description: restarted ? t('nodes.toast.restarted') : undefined,
  }
}
