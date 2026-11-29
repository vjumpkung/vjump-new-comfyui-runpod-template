import type { NodeJob } from '@/shared/api/contracts/NodeJob'
import { t } from '@/shared/i18n/t'
import { formatDateTime } from '@/shared/lib/format'
import { Badge } from '@/shared/ui/badge'

import { dependencyLabel, itemChip, itemTitle, jobChip, MAX_NODE_LOG_LINES } from './node-model'

const columns = [
  'nodes.progress.repository',
  'nodes.progress.status',
  'nodes.progress.dependencies',
  'nodes.progress.message',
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
        <table className="w-full text-left">
          <thead className="bg-secondary text-secondary-foreground">
            <tr>
              {columns.map((label) => (
                <th scope="col" key={label} className="px-3 py-2 text-label">
                  {t(label)}
                </th>
              ))}
            </tr>
          </thead>
          <tbody>
            {job.results.map((item) => {
              const logs = item.logs.slice(-MAX_NODE_LOG_LINES)
              return (
                <tr key={item.index} className="border-b align-top last:border-b-0">
                  <th
                    scope="row"
                    className="max-w-64 px-3 py-3 text-left text-control wrap-anywhere"
                  >
                    {itemTitle(item)}
                  </th>
                  <td className="px-3 py-3">
                    <Badge variant={itemChip(item.status)}>{t(`nodes.item.${item.status}`)}</Badge>
                  </td>
                  <td className="px-3 py-3 text-control">
                    {dependencyLabel(item.dependency_method)}
                  </td>
                  <td className="min-w-64 px-3 py-3 text-control">
                    <div className="wrap-anywhere">{item.message}</div>
                    {logs.length > 0 && (
                      <details className="mt-2 text-label">
                        <summary className="w-fit cursor-pointer text-muted-foreground">
                          {t('nodes.progress.logs', { count: logs.length })}
                        </summary>
                        <pre
                          role="region"
                          tabIndex={0}
                          aria-label={t('nodes.progress.logsFor', { name: itemTitle(item) })}
                          className="mt-2 max-h-120 max-w-xl overflow-auto rounded-xl bg-code-bg px-3 py-2 font-mono text-code-block whitespace-pre text-code-fg"
                        >
                          {logs.join('\n')}
                        </pre>
                      </details>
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
