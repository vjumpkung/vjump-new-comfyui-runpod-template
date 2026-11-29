import { useQuery } from '@tanstack/react-query'
import type { RefObject } from 'react'

import { CustomUrl } from '@/features/models/custom-url'
import { DownloadQueue } from '@/features/models/download-queue'
import { ImportExport } from '@/features/models/import-export'
import { Packs } from '@/features/models/packs'
import type { DownloadRequest } from '@/shared/api/contracts/DownloadRequest'
import { t } from '@/shared/i18n/t'
import { formatBytes } from '@/shared/lib/format'
import { Section } from '@/shared/ui/section'

import type { ManagerState } from './manager-state'
import { LoadState } from './shell/load-state'

export function ModelsPage({
  manager,
  pollInterval,
  submit,
  pending,
  submitRef,
  free,
}: {
  manager: ManagerState
  pollInterval: number | false
  submit: (request: DownloadRequest) => void
  pending: boolean
  submitRef: RefObject<HTMLButtonElement | null>
  free?: number
}) {
  const catalog = useQuery({ ...manager.catalog, refetchInterval: pollInterval })
  const downloads = useQuery({ ...manager.downloads, refetchInterval: pollInterval })
  const categories = useQuery({ ...manager.categories, refetchInterval: pollInterval })

  return (
    <>
      <Section title={t('models.packs')}>
        <LoadState query={catalog} section={t('models.catalog')}>
          {(data) => (
            <Packs
              catalog={data}
              previewOptions={manager.packPreview}
              refreshPacks={manager.refreshPacks}
              reloadDownloads={manager.reloadDownloads}
            />
          )}
        </LoadState>
      </Section>
      <Section title={t('models.custom')}>
        <LoadState query={categories} section={t('models.category')}>
          {(data) => (
            <CustomUrl categories={data} submit={submit} pending={pending} submitRef={submitRef} />
          )}
        </LoadState>
      </Section>
      <Section title={t('models.queue')}>
        <p className="text-label text-muted-foreground">
          {t('models.queue.volume', {
            free: free === undefined ? t('app.unknown') : formatBytes(free),
          })}
        </p>
        <LoadState query={downloads} section={t('models.queue')}>
          {(jobs) => <DownloadQueue jobs={jobs} run={manager.runDownloadAction} />}
        </LoadState>
      </Section>
      <Section title={t('models.importExport')}>
        <ImportExport reloadDownloads={manager.reloadDownloads} />
      </Section>
    </>
  )
}
