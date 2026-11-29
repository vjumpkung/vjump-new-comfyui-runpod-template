import { Ellipsis } from 'lucide-react'
import { memo, useRef, useState } from 'react'
import { toast } from 'sonner'

import type { DownloadJob } from '@/shared/api/contracts/DownloadJob'
import { ApiError } from '@/shared/api/http'
import type { DownloadAction } from '@/shared/api/models'
import { t } from '@/shared/i18n/t'
import { formatBytes } from '@/shared/lib/format'
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogTitle,
} from '@/shared/ui/alert-dialog'
import { Badge } from '@/shared/ui/badge'
import { Button } from '@/shared/ui/button'
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuGroup,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from '@/shared/ui/dropdown-menu'
import { Empty } from '@/shared/ui/empty'

import { availableActions, formatEta } from './queue-model'

type RunAction = (id: string, action: DownloadAction) => Promise<void>

function Progress({ job }: { job: DownloadJob }) {
  const { bytes_done, bytes_total, speed_bps, eta_s, estimated } = job
  const bytes = formatBytes(bytes_done)
  const detail = bytes_total == null ? bytes : `${bytes} / ${formatBytes(bytes_total)}`
  return (
    <div className="grid gap-1 text-label tabular">
      <div className="flex flex-wrap items-center gap-x-2">
        <span>{detail}</span>
        {estimated && <span className="text-muted-foreground">{t('models.queue.estimated')}</span>}
      </div>
      <progress
        aria-label={t('models.queue.progressFor', { name: job.name })}
        aria-valuetext={detail}
        className="vram-progress block h-2 w-full"
        max={bytes_total != null && bytes_total > 0 ? bytes_total : 1}
        value={
          bytes_total != null && bytes_total > 0
            ? bytes_done
            : job.state === 'downloading'
              ? undefined
              : Number(job.state === 'completed')
        }
      />
      <div className="flex flex-wrap gap-x-2 text-muted-foreground">
        {speed_bps != null && (
          <span>{t('models.queue.speed', { speed: formatBytes(speed_bps) })}</span>
        )}
        {eta_s != null && <span>{t('models.queue.eta', { duration: formatEta(eta_s) })}</span>}
      </div>
    </div>
  )
}

const DownloadRow = memo(function DownloadRow({ job, run }: { job: DownloadJob; run: RunAction }) {
  const [pending, setPending] = useState(false)
  const [confirmResume, setConfirmResume] = useState(false)
  const trigger = useRef<HTMLButtonElement>(null)
  const actions = availableActions(job.state)

  async function runAction(action: DownloadAction) {
    setPending(true)
    try {
      await run(job.id, action)
      toast.success(t(`models.action.${action}.done`))
    } catch (error) {
      toast.error(
        t(
          error instanceof ApiError && error.code === 'invalid_transition'
            ? 'models.action.invalidTransition'
            : 'error.generic',
        ),
      )
    } finally {
      setPending(false)
    }
  }

  return (
    <tr className="border-b align-top last:border-b-0">
      <th scope="row" className="px-3 py-3 text-left text-control wrap-anywhere">
        {job.name}
        {job.failure && (
          <div className="mt-1 text-label text-muted-foreground">{job.failure.message}</div>
        )}
      </th>
      <td className="px-3 py-3 text-control wrap-anywhere">{job.category}</td>
      <td className="px-3 py-3 text-control">{t(`models.provider.${job.provider}`)}</td>
      <td className="px-3 py-3">
        <Badge
          variant={
            job.state === 'failed'
              ? 'destructive'
              : job.state === 'completed'
                ? 'secondary'
                : 'outline'
          }
        >
          {t(`models.state.${job.state}`)}
        </Badge>
      </td>
      <td className="px-3 py-3">
        <Progress job={job} />
      </td>
      <td className="p-2">
        {actions.length > 0 && (
          <DropdownMenu>
            <DropdownMenuTrigger
              ref={trigger}
              render={<Button size="icon-sm" variant="ghost" />}
              aria-label={t('models.queue.actionsFor', { name: job.name })}
              disabled={pending}
            >
              <Ellipsis aria-hidden="true" />
            </DropdownMenuTrigger>
            <DropdownMenuContent align="end">
              <DropdownMenuGroup>
                {actions.map((action) => (
                  <DropdownMenuItem
                    key={action}
                    onClick={() => {
                      if (action === 'resume' && job.engine !== 'aria2') setConfirmResume(true)
                      else void runAction(action)
                    }}
                  >
                    {t(`models.action.${action}`)}
                  </DropdownMenuItem>
                ))}
              </DropdownMenuGroup>
            </DropdownMenuContent>
          </DropdownMenu>
        )}
        {confirmResume && (
          <AlertDialog open onOpenChange={setConfirmResume}>
            <AlertDialogContent finalFocus={trigger}>
              <AlertDialogTitle>{t('models.resume.title')}</AlertDialogTitle>
              <AlertDialogDescription>
                {t('models.resume.restart', { name: job.name })}
              </AlertDialogDescription>
              <AlertDialogFooter>
                <AlertDialogCancel>{t('common.cancel')}</AlertDialogCancel>
                <AlertDialogAction
                  onClick={() => {
                    setConfirmResume(false)
                    void runAction('resume')
                  }}
                >
                  {t('models.action.resume')}
                </AlertDialogAction>
              </AlertDialogFooter>
            </AlertDialogContent>
          </AlertDialog>
        )}
      </td>
    </tr>
  )
})

const columns = [
  ['models.queue.name', 'w-auto'],
  ['common.category', 'w-32'],
  ['models.queue.provider', 'w-32'],
  ['models.queue.status', 'w-36'],
  ['models.queue.progress', 'w-52'],
  ['models.queue.actions', 'w-24'],
] as const

export function DownloadQueue({ jobs, run }: { jobs: DownloadJob[]; run: RunAction }) {
  if (jobs.length === 0) return <Empty>{t('models.queue.empty')}</Empty>
  return (
    <div
      role="region"
      tabIndex={0}
      aria-label={t('models.queue')}
      className="max-h-[min(28rem,60dvh)] min-w-0 overflow-auto scroll-pt-10 rounded-lg border [scrollbar-gutter:stable]"
    >
      <table className="w-full min-w-[52rem] table-fixed text-left">
        <thead className="sticky top-0 z-10 bg-secondary text-secondary-foreground">
          <tr>
            {columns.map(([label, width]) => (
              <th scope="col" key={label} className={`px-3 py-2 text-label ${width}`}>
                {t(label)}
              </th>
            ))}
          </tr>
        </thead>
        <tbody>
          {jobs.map((job) => (
            <DownloadRow key={job.id} job={job} run={run} />
          ))}
        </tbody>
      </table>
    </div>
  )
}
