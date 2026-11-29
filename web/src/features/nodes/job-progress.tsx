import type { NodeJob } from '@/shared/api/contracts/NodeJob'
import { t } from '@/shared/i18n/t'
import { formatDateTime } from '@/shared/lib/format'
import { Badge } from '@/shared/ui/badge'
import { Button } from '@/shared/ui/button'
import {
  Dialog,
  DialogClose,
  DialogContent,
  DialogFooter,
  DialogTitle,
  DialogTrigger,
} from '@/shared/ui/dialog'

import { dependencyLabel, itemChip, itemTitle, jobChip, MAX_NODE_LOG_LINES } from './node-model'

const columns = [
  ['nodes.progress.repository', 'w-1/4'],
  ['nodes.progress.status', 'w-36'],
  ['nodes.progress.dependencies', 'w-36'],
  ['nodes.progress.message', 'w-auto'],
] as const

export function JobProgress({ job }: { job: NodeJob }) {
  return (
    <div className="grid gap-4">
      <div role="status" className="flex flex-wrap items-center gap-x-3 gap-y-1">
        <Badge variant={jobChip(job.status)}>{t(`nodes.job.${job.status}`)}</Badge>
        <span className="text-control wrap-anywhere">{job.message}</span>
        <span className="text-label text-muted-foreground">{formatDateTime(job.created_at)}</span>
      </div>
      <div
        role="region"
        tabIndex={0}
        aria-label={t('nodes.progress')}
        className="min-w-0 overflow-x-auto rounded-lg border"
      >
        <table className="w-full min-w-[40rem] table-fixed text-left">
          <thead className="bg-secondary text-secondary-foreground">
            <tr>
              {columns.map(([label, width]) => (
                <th scope="col" key={label} className={`px-3 py-2 text-label ${width}`}>
                  {t(label)}
                </th>
              ))}
            </tr>
          </thead>
          <tbody>
            {job.results.map((item) => {
              const logs = item.logs.slice(-MAX_NODE_LOG_LINES)
              const name = itemTitle(item)
              const logTitle = t('nodes.progress.logsFor', { name })
              return (
                <tr key={item.index} className="border-b align-top last:border-b-0">
                  <th scope="row" className="px-3 py-3 text-left text-control wrap-anywhere">
                    {name}
                  </th>
                  <td className="px-3 py-3">
                    <Badge variant={itemChip(item.status)}>{t(`nodes.item.${item.status}`)}</Badge>
                  </td>
                  <td className="px-3 py-3 text-control wrap-anywhere">
                    {dependencyLabel(item.dependency_method)}
                  </td>
                  <td className="px-3 py-3 text-control">
                    <div className="wrap-anywhere">{item.message}</div>
                    {logs.length > 0 && (
                      <Dialog>
                        <DialogTrigger render={<Button variant="outline" className="mt-2" />}>
                          {t('nodes.progress.logs', { count: logs.length })}
                        </DialogTrigger>
                        <DialogContent
                          className="max-h-[calc(100dvh-2rem)] grid-rows-[auto_minmax(0,1fr)_auto] gap-4 sm:max-w-2xl"
                          showCloseButton={false}
                        >
                          <DialogTitle className="wrap-anywhere">{logTitle}</DialogTitle>
                          <pre
                            role="region"
                            tabIndex={0}
                            aria-label={logTitle}
                            className="max-h-120 min-w-0 overflow-auto rounded-xl bg-code-bg px-3 py-2 font-mono text-code-block whitespace-pre text-code-fg"
                          >
                            {logs.join('\n')}
                          </pre>
                          <DialogFooter>
                            <DialogClose render={<Button variant="outline" />}>
                              {t('common.close')}
                            </DialogClose>
                          </DialogFooter>
                        </DialogContent>
                      </Dialog>
                    )}
                  </td>
                </tr>
              )
            })}
          </tbody>
        </table>
      </div>
    </div>
  )
}
