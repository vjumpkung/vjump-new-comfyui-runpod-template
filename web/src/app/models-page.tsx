import { Select } from '@base-ui/react/select'
import { useQuery } from '@tanstack/react-query'
import { Check, ChevronDown } from 'lucide-react'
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
import { QUEUE_SECTION_ID, revealQueue } from './reveal-queue'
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
        <Select.Root value={category} onValueChange={(value) => setChosen(value ?? undefined)}>
          <Select.Trigger
            id="library-category"
            className={`${inputClass} flex items-center justify-between gap-2`}
          >
            <Select.Value />
            <Select.Icon>
              <ChevronDown className="size-4 text-muted-foreground" aria-hidden="true" />
            </Select.Icon>
          </Select.Trigger>
          <Select.Portal>
            <Select.Positioner sideOffset={4} alignItemWithTrigger={false} className="isolate z-50">
              <Select.Popup className="max-h-(--available-height) w-(--anchor-width) overflow-auto rounded-lg border bg-popover p-1 text-popover-foreground shadow-md">
                {categories.map(({ name }) => (
                  <Select.Item
                    key={name}
                    value={name}
                    className="flex min-h-9 cursor-default items-center justify-between gap-2 rounded-md px-3 text-control data-highlighted:bg-accent data-highlighted:text-accent-foreground"
                  >
                    <Select.ItemText>{name}</Select.ItemText>
                    <Select.ItemIndicator>
                      <Check className="size-4" aria-hidden="true" />
                    </Select.ItemIndicator>
                  </Select.Item>
                ))}
              </Select.Popup>
            </Select.Positioner>
          </Select.Portal>
        </Select.Root>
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
  const reloadAndReveal = () => {
    revealQueue()
    return manager.reloadDownloads()
  }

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
      <Section id={QUEUE_SECTION_ID} title={t('models.queue')}>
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
        <ImportExport reloadDownloads={reloadAndReveal} />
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
              reloadDownloads={reloadAndReveal}
            />
          )}
        </LoadState>
      </Section>
    </>
  )
}
