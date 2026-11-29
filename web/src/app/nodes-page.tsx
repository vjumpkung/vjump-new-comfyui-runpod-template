import { useQuery } from '@tanstack/react-query'
import { useState } from 'react'

import { InstallForm } from '@/features/nodes/install-form'
import { JobHistory } from '@/features/nodes/job-history'
import { JobProgress } from '@/features/nodes/job-progress'
import { isJobActive, jobProgress } from '@/features/nodes/node-model'
import { t } from '@/shared/i18n/t'
import { Empty } from '@/shared/ui/empty'
import { Section } from '@/shared/ui/section'

import type { ManagerState } from './manager-state'
import { LoadState } from './shell/load-state'

export function NodesPage({
  manager,
  pollInterval,
}: {
  manager: ManagerState
  pollInterval: number | false
}) {
  const [picked, setPicked] = useState<string>()
  const jobs = useQuery({ ...manager.nodeJobs, refetchInterval: pollInterval })
  const selected = picked ?? jobs.data?.[0]?.job_id
  const job = useQuery({
    ...manager.nodeJob(selected ?? ''),
    enabled: selected !== undefined,
    refetchInterval: pollInterval,
  })
  const running = jobs.data?.find((entry) => isJobActive(entry.status))

  return (
    <>
      <Section title={t('nodes.install')}>
        <InstallForm
          active={running && jobProgress(running)}
          submit={async (urls) => {
            const created = await manager.submitNodeJob(urls)
            setPicked(created.job_id)
          }}
        />
      </Section>
      <Section title={t('nodes.progress')}>
        {selected === undefined ? (
          <LoadState query={jobs} section={t('nodes.progress')}>
            {() => <Empty>{t('nodes.progress.empty')}</Empty>}
          </LoadState>
        ) : (
          <LoadState query={job} section={t('nodes.progress')}>
            {(data) => <JobProgress job={data} />}
          </LoadState>
        )}
      </Section>
      <Section title={t('nodes.history')}>
        <LoadState query={jobs} section={t('nodes.history')}>
          {(data) => <JobHistory jobs={data} selected={selected} select={setPicked} />}
        </LoadState>
      </Section>
    </>
  )
}
