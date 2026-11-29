import type { NodeJobSummary } from '@/shared/api/contracts/NodeJobSummary'
import { t } from '@/shared/i18n/t'
import { formatDateTime } from '@/shared/lib/format'
import { Badge } from '@/shared/ui/badge'
import { Empty } from '@/shared/ui/empty'

import { jobChip } from './node-model'

const columns = ['nodes.history.time', 'nodes.history.items', 'nodes.history.status'] as const

export function JobHistory({
  jobs,
  selected,
  select,
}: {
  jobs: NodeJobSummary[]
  selected?: string
  select: (id: string) => void
}) {
  if (jobs.length === 0) return <Empty>{t('nodes.history.empty')}</Empty>
  return (
    <div
      role="region"
      tabIndex={0}
      aria-label={t('nodes.history')}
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
          {jobs.map((job) => (
            <tr key={job.job_id} className="border-b last:border-b-0">
              <th scope="row" className="px-3 py-2 text-left font-normal">
                <button
                  type="button"
                  aria-pressed={job.job_id === selected}
                  onClick={() => select(job.job_id)}
                  className="min-h-8 cursor-pointer text-left text-control underline-offset-4 hover:underline aria-pressed:font-semibold"
                >
                  {formatDateTime(job.created_at)}
                </button>
              </th>
              <td className="px-3 py-2 text-control tabular">{job.results.length}</td>
              <td className="px-3 py-2">
                <Badge variant={jobChip(job.status)}>{t(`nodes.job.${job.status}`)}</Badge>
              </td>
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  )
}
