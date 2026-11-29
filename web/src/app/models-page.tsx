import { useQuery } from '@tanstack/react-query'
import { useState, type RefObject } from 'react'

import { CustomUrl } from '@/features/models/custom-url'
import { DownloadQueue } from '@/features/models/download-queue'
import { ImportExport } from '@/features/models/import-export'
import { ModelLibrary } from '@/features/models/library'
import { Packs } from '@/features/models/packs'
import type { DownloadRequest } from '@/shared/api/contracts/DownloadRequest'
import type { ModelCategory } from '@/shared/api/contracts/ModelCategory'
import { listModels } from '@/shared/api/files'
import { t } from '@/shared/i18n/t'
import { formatBytes } from '@/shared/lib/format'
import { Empty } from '@/shared/ui/empty'
import { Field, FieldLabel } from '@/shared/ui/field'
import { inputClass } from '@/shared/ui/input'
import { Section } from '@/shared/ui/section'

import type { ManagerState } from './manager-state'
import { LoadState } from './shell/load-state'

function LibrarySection({ categories }: { categories: ModelCategory[] }) {
  const [chosen, setChosen] = useState<string>()
  const category = categories.find(({ name }) => name === chosen)?.name ?? categories[0]?.name
  const models = useQuery({
    queryKey: ['library', category],
    queryFn: ({ signal }) => listModels(category ?? '', signal),
    enabled: category !== undefined,
  })
  if (category === undefined) return <Empty>{t('library.empty')}</Empty>
  return (
    <>
      <Field className="max-w-xs">
        <FieldLabel htmlFor="library-category">{t('library.category')}</FieldLabel>
        <select
          className={inputClass}
          id="library-category"
          value={category}
          onChange={(event) => setChosen(event.target.value)}
        >
          {categories.map(({ name }) => (
            <option key={name}>{name}</option>
          ))}
        </select>
      </Field>
      <LoadState query={models} section={t('library.title')}>
        {(files) => <ModelLibrary key={category} category={category} files={files} />}
      </LoadState>
    </>
  )
}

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
      <Section title={t('models.custom')}>
        <CustomUrl
          categories={categories.data}
          categoriesPending={categories.isPending}
          categoryError={categories.isError && categories.data === undefined}
          retryCategories={() => void categories.refetch()}
          submit={submit}
          pending={pending}
          submitRef={submitRef}
        />
      </Section>
      <Section title={t('models.queue')}>
        <p className="text-label text-muted-foreground">
          {t('models.queue.volume', {
            free: free === undefined ? t('common.unavailable') : formatBytes(free),
          })}
        </p>
        <LoadState query={downloads} section={t('models.queue')}>
          {(jobs) => <DownloadQueue jobs={jobs} run={manager.runDownloadAction} />}
        </LoadState>
      </Section>
      <Section title={t('models.importExport')}>
        <ImportExport reloadDownloads={manager.reloadDownloads} />
      </Section>
      <Section title={t('library.title')}>
        <LoadState query={categories} section={t('library.title')}>
          {(data) => <LibrarySection categories={data} />}
        </LoadState>
      </Section>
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
    </>
  )
}
