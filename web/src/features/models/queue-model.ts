import type { DownloadState } from '@/shared/api/contracts/DownloadState'
import type { DownloadAction } from '@/shared/api/models'

const actions: Record<DownloadState, DownloadAction[]> = {
  queued: ['pause', 'cancel'],
  resolving: ['cancel'],
  downloading: ['pause', 'cancel'],
  verifying: [],
  paused: ['resume', 'cancel'],
  completed: ['remove'],
  failed: ['retry', 'remove'],
  cancelled: ['retry', 'remove'],
}

export function availableActions(state: DownloadState): DownloadAction[] {
  return actions[state]
}

export function formatEta(seconds: number): string {
  const total = Math.max(0, Math.ceil(seconds))
  const minutes = Math.floor(total / 60)
  const remainder = String(total % 60).padStart(2, '0')
  if (minutes < 60) return `${minutes}:${remainder}`
  return `${Math.floor(minutes / 60)}:${String(minutes % 60).padStart(2, '0')}:${remainder}`
}
