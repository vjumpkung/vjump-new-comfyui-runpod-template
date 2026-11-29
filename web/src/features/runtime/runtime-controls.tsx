import { ChevronDown, Play, RotateCw, Square } from 'lucide-react'
import { useRef, useState } from 'react'

import type { RuntimeStatus } from '@/shared/api/contracts/RuntimeStatus'
import type { RuntimeAction } from '@/shared/api/manager'
import { t } from '@/shared/i18n/t'
import { formatNumber } from '@/shared/lib/format'
import { Alert, AlertDescription, AlertTitle } from '@/shared/ui/alert'
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from '@/shared/ui/alert-dialog'
import { Badge } from '@/shared/ui/badge'
import { Button } from '@/shared/ui/button'
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from '@/shared/ui/dropdown-menu'

import { canRun, exitMessage } from './runtime-model'

const controls = [
  { action: 'start', Icon: Play },
  { action: 'stop', Icon: Square },
  { action: 'restart', Icon: RotateCw },
] as const

export interface RuntimeControlsProps {
  status?: RuntimeStatus
  pending: boolean
  run: (action: RuntimeAction) => void
}

export function RuntimeControls({
  status,
  pending,
  run,
  compact = false,
}: RuntimeControlsProps & { compact?: boolean }) {
  const [confirmation, setConfirmation] = useState<Exclude<RuntimeAction, 'start'>>()
  const returnFocus = useRef<HTMLElement | null>(null)
  const menuTrigger = useRef<HTMLButtonElement>(null)
  const state = status?.state
  const label = t(state === undefined ? 'runtime.checking' : `runtime.${state}`)
  const tone =
    state === 'running'
      ? 'bg-secondary text-ink border-ink dark:border-transparent'
      : state === 'crashed'
        ? 'bg-accent text-ink border-ink dark:border-transparent'
        : state === 'starting' || state === 'stopping'
          ? 'bg-primary text-ink border-ink dark:border-transparent'
          : 'bg-muted text-foreground border-border'

  function select(action: RuntimeAction, trigger?: HTMLElement) {
    if (action === 'start') {
      run(action)
      return
    }
    returnFocus.current = trigger ?? menuTrigger.current
    setConfirmation(action)
  }

  return (
    <>
      {compact ? (
        <DropdownMenu>
          <DropdownMenuTrigger
            ref={menuTrigger}
            render={
              <Button
                variant="outline"
                className={`${tone} px-3 hover:text-foreground max-[24rem]:px-2 max-[24rem]:text-xs`}
              />
            }
            aria-label={`${t('runtime.actions')} · ${label}`}
          >
            <span role="status">{label}</span>
            <ChevronDown data-icon="inline-end" className="max-[26rem]:hidden" aria-hidden="true" />
          </DropdownMenuTrigger>
          <DropdownMenuContent align="end" className="z-50 border bg-popover shadow-lg">
            {controls.map(({ action, Icon }) => (
              <DropdownMenuItem
                key={action}
                className="min-h-10"
                disabled={pending || !canRun(state, action)}
                onClick={() => select(action)}
              >
                <Icon aria-hidden="true" />
                {t(`runtime.${action}`)}
              </DropdownMenuItem>
            ))}
          </DropdownMenuContent>
        </DropdownMenu>
      ) : (
        <div
          role="group"
          aria-label={t('runtime.actions')}
          className="flex flex-wrap items-center gap-2"
          aria-busy={pending}
        >
          <Badge
            variant="outline"
            role="status"
            className={`${tone} h-auto px-3 py-1 text-(length:--text-label) leading-(--text-label--line-height)`}
          >
            {label}
          </Badge>
          {controls.map(({ action, Icon }) => (
            <Button
              key={action}
              variant="outline"
              disabled={pending || !canRun(state, action)}
              onClick={(event) => select(action, event.currentTarget)}
            >
              <Icon data-icon="inline-start" aria-hidden="true" />
              {t(`runtime.${action}`)}
            </Button>
          ))}
        </div>
      )}
      <AlertDialog
        open={confirmation !== undefined}
        onOpenChange={(open) => {
          if (!open) setConfirmation(undefined)
        }}
      >
        <AlertDialogContent finalFocus={returnFocus}>
          {confirmation && (
            <>
              <AlertDialogHeader>
                <AlertDialogTitle>{t(`runtime.${confirmation}.confirm`)}</AlertDialogTitle>
                <AlertDialogDescription>
                  {t(`runtime.${confirmation}.description`)}
                </AlertDialogDescription>
              </AlertDialogHeader>
              <AlertDialogFooter>
                <AlertDialogCancel>{t('common.cancel')}</AlertDialogCancel>
                <AlertDialogAction
                  variant="outline"
                  disabled={pending || !canRun(state, confirmation)}
                  onClick={() => {
                    run(confirmation)
                    setConfirmation(undefined)
                  }}
                >
                  {t(`runtime.${confirmation}`)}
                </AlertDialogAction>
              </AlertDialogFooter>
            </>
          )}
        </AlertDialogContent>
      </AlertDialog>
    </>
  )
}

export function RuntimeDetail({ status }: { status: RuntimeStatus }) {
  if (status.state === 'external')
    return (
      <Alert>
        <AlertDescription>{t('runtime.external.detail')}</AlertDescription>
      </Alert>
    )
  if (status.state !== 'crashed') return null
  const exit = status.last_exit
  return (
    <Alert>
      <AlertTitle>{exitMessage(exit?.reason)}</AlertTitle>
      <AlertDescription>
        {exit?.code !== undefined && (
          <p>{t('runtime.exitCode', { code: formatNumber(exit.code) })}</p>
        )}
        {exit?.signal !== undefined && (
          <p>{t('runtime.signal', { signal: formatNumber(exit.signal) })}</p>
        )}
        {status.last_lines && status.last_lines.length > 0 && (
          <pre
            className="mt-3 max-h-48 overflow-auto rounded-xl bg-code-bg p-3 font-mono text-code-block text-code-fg"
            tabIndex={0}
            aria-label={t('logs.title')}
          >
            {status.last_lines.join('\n')}
          </pre>
        )}
      </AlertDescription>
    </Alert>
  )
}
