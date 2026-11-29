import type { RuntimeState } from '@/shared/api/contracts/RuntimeState'
import { ApiError } from '@/shared/api/http'
import type { RuntimeAction } from '@/shared/api/manager'
import { t, type MessageKey } from '@/shared/i18n/t'

const actions: Record<RuntimeState, RuntimeAction[]> = {
  stopped: ['start', 'restart'],
  starting: ['stop', 'restart'],
  running: ['stop', 'restart'],
  stopping: [],
  crashed: ['start', 'stop', 'restart'],
  external: [],
}

export function canRun(state: RuntimeState | undefined, action: RuntimeAction): boolean {
  return state !== undefined && actions[state].includes(action)
}

const errorKeys = {
  network: 'error.network',
  busy: 'error.busy',
  external_runtime: 'error.external_runtime',
  invalid_transition: 'error.invalid_transition',
  unavailable: 'error.unavailable',
  unauthorized: 'error.unauthorized',
} satisfies Record<string, MessageKey>

export function runtimeError(error: unknown): string {
  if (error instanceof ApiError && Object.hasOwn(errorKeys, error.code)) {
    return t(errorKeys[error.code as keyof typeof errorKeys])
  }
  return t('error.generic')
}

const exitKeys = {
  start_failed: 'exit.start_failed',
  stop_failed: 'exit.stop_failed',
  ready_timeout: 'exit.readiness_timeout',
  exited: 'exit.unexpected_exit',
} satisfies Record<string, MessageKey>

export function exitMessage(reason?: string): string {
  return reason && Object.hasOwn(exitKeys, reason)
    ? t(exitKeys[reason as keyof typeof exitKeys])
    : t('runtime.crash')
}
