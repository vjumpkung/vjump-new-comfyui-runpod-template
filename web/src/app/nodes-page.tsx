import { Tabs } from '@base-ui/react/tabs'
import { useQuery } from '@tanstack/react-query'
import { useState } from 'react'

import { InstallForm } from '@/features/nodes/install-form'
import { InstalledNodes } from '@/features/nodes/installed'
import { JobHistory } from '@/features/nodes/job-history'
import { JobProgress } from '@/features/nodes/job-progress'
import { isJobActive, jobProgress } from '@/features/nodes/node-model'
import { listInstalledNodes } from '@/shared/api/nodes'
import { t } from '@/shared/i18n/t'
import { buttonVariants } from '@/shared/ui/button'
import { Empty } from '@/shared/ui/empty'
import { Section } from '@/shared/ui/section'

import type { ManagerState } from './manager-state'
import { LoadState } from './shell/load-state'

export function NodesPage({
  manager,
  pollInterval,
  restart,
  canRestart,
}: {
  manager: ManagerState
  pollInterval: number | false
  restart: () => Promise<void>
  canRestart: boolean
}) {
  const [tab, setTab] = useState('install')
  const installed = useQuery({
    queryKey: ['installed-nodes'],
    queryFn: ({ signal }) => listInstalledNodes(signal),
    enabled: tab === 'installed',
    refetchInterval: pollInterval,
  })
  const tabClass = buttonVariants({
    variant: 'ghost',
    className: 'data-active:bg-primary data-active:text-primary-foreground',
  })

  return (
    <Tabs.Root
      value={tab}
      onValueChange={(value) => {
        if (typeof value === 'string') setTab(value)
      }}
      className="grid gap-5"
    >
      <Tabs.List
        aria-label={t('nav.customNodes')}
        className="flex w-fit flex-wrap gap-1 rounded-full bg-muted p-1"
      >
        <Tabs.Tab className={tabClass} value="install">
          {t('nodes.install')}
        </Tabs.Tab>
        <Tabs.Tab className={tabClass} value="installed">
          {t('nodes.installed')}
        </Tabs.Tab>
      </Tabs.List>
      <Tabs.Panel value="install" keepMounted className="grid gap-10 data-hidden:hidden">
        <InstallPanel manager={manager} pollInterval={pollInterval} />
      </Tabs.Panel>
      <Tabs.Panel value="installed" keepMounted>
        <Section title={t('nodes.installed')}>
          <LoadState query={installed} section={t('nodes.installed')}>
            {(nodes) => <InstalledNodes nodes={nodes} restart={restart} canRestart={canRestart} />}
          </LoadState>
        </Section>
      </Tabs.Panel>
    </Tabs.Root>
  )
}

function InstallPanel({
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
