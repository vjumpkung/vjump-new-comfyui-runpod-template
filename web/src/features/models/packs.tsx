import { useMutation, useQuery, type UseQueryOptions } from '@tanstack/react-query'
import { ChevronDown, ChevronRight, RefreshCw } from 'lucide-react'
import { useEffect, useId, useState } from 'react'
import { toast } from 'sonner'

import type { CatalogPack } from '@/shared/api/contracts/CatalogPack'
import type { CatalogSnapshot } from '@/shared/api/contracts/CatalogSnapshot'
import type { PackPreview } from '@/shared/api/contracts/PackPreview'
import { queuePacks } from '@/shared/api/models'
import { t } from '@/shared/i18n/t'
import { formatBytes } from '@/shared/lib/format'
import { Alert, AlertDescription } from '@/shared/ui/alert'
import { Badge } from '@/shared/ui/badge'
import { Button, buttonVariants } from '@/shared/ui/button'
import { Checkbox } from '@/shared/ui/checkbox'
import { Empty } from '@/shared/ui/empty'
import { Skeleton } from '@/shared/ui/skeleton'

export type PreviewOptions = (
  id: string,
) => UseQueryOptions<PackPreview, Error, PackPreview, string[]>

function CatalogAge({ timestamp }: { timestamp: number }) {
  const [now, setNow] = useState(Date.now)
  useEffect(() => {
    const timer = setInterval(() => setNow(Date.now()), 60_000)
    return () => clearInterval(timer)
  }, [])
  const age = Math.max(0, (now - timestamp) / 60_000)
  const relative = new Intl.RelativeTimeFormat(document.documentElement.lang || 'en')
  const label =
    age < 1
      ? t('models.catalog.justNow')
      : age < 60
        ? relative.format(-Math.floor(age), 'minute')
        : age < 1440
          ? relative.format(-Math.floor(age / 60), 'hour')
          : relative.format(-Math.floor(age / 1440), 'day')
  return <time dateTime={new Date(timestamp).toISOString()}>{label}</time>
}

function Preview({
  options,
  name,
  excluded,
  toggleItem,
  pending,
}: {
  options: ReturnType<PreviewOptions>
  name: string
  excluded: Set<string>
  toggleItem: (url: string, include: boolean) => void
  pending: boolean
}) {
  const preview = useQuery(options)
  if (!preview.data) {
    return preview.isError ? (
      <Alert>
        <AlertDescription className="flex flex-wrap items-center gap-3">
          {t('error.load', { section: name })}
          <Button variant="outline" onClick={() => void preview.refetch()}>
            {t('common.retry')}
          </Button>
        </AlertDescription>
      </Alert>
    ) : (
      <div role="status">
        <span className="sr-only">{t('common.loading')}</span>
        <Skeleton className="h-5 w-2/3" aria-hidden="true" />
      </div>
    )
  }
  const { items, invalid } = preview.data
  return (
    <fieldset className="grid min-w-0 gap-2" disabled={pending}>
      <legend className="sr-only">{t('models.pack.items', { name })}</legend>
      {items.length === 0 ? (
        <Empty>{t('models.pack.empty')}</Empty>
      ) : (
        <ul className="grid gap-1">
          {items.map(({ name, url, type, size_bytes, present }, index) => (
            <li key={`${url}-${index}`}>
              <label className="flex min-h-10 cursor-pointer flex-wrap items-center gap-3 text-control">
                <Checkbox
                  checked={!excluded.has(url)}
                  disabled={pending}
                  onCheckedChange={(checked) => toggleItem(url, checked)}
                />
                <span className="min-w-0 flex-1 wrap-anywhere">{name}</span>
                <span className="text-label text-muted-foreground">
                  {size_bytes == null ? t('models.pack.sizeUnknown') : formatBytes(size_bytes)}
                </span>
                {present && <Badge variant="secondary">{t('models.pack.present')}</Badge>}
                <Badge variant="outline">{type}</Badge>
              </label>
            </li>
          ))}
        </ul>
      )}
      {invalid.length > 0 && (
        <p className="text-label text-muted-foreground">
          {t('models.pack.invalid', { count: invalid.length })}
        </p>
      )}
    </fieldset>
  )
}

function Pack({
  pack,
  checked,
  togglePack,
  excluded,
  toggleItem,
  previewOptions,
  pending,
}: {
  pack: CatalogPack
  checked: boolean
  togglePack: (id: string, checked: boolean) => void
  excluded: Set<string>
  toggleItem: (url: string, include: boolean) => void
  previewOptions: PreviewOptions
  pending: boolean
}) {
  const [expanded, setExpanded] = useState(false)
  const previewId = useId()
  const Icon = expanded ? ChevronDown : ChevronRight
  return (
    <li className="grid min-w-0 border-b last:border-b-0">
      <div className="flex min-w-0 flex-wrap items-center justify-between gap-x-3">
        <label className="flex min-h-10 min-w-0 cursor-pointer items-center gap-3 text-control">
          <Checkbox
            checked={checked}
            disabled={pending}
            onCheckedChange={(checked) => togglePack(pack.id, checked)}
          />
          <span className="wrap-anywhere">{pack.name}</span>
        </label>
        <Button
          variant="ghost"
          size="sm"
          aria-expanded={expanded}
          aria-controls={previewId}
          aria-label={t('models.pack.previewFor', { name: pack.name })}
          onClick={() => setExpanded(!expanded)}
        >
          <Icon data-icon="inline-start" aria-hidden="true" />
          {t('models.pack.preview')}
        </Button>
      </div>
      <div id={previewId} hidden={!expanded} className="pb-2 pl-3 sm:pl-8">
        {expanded && (
          <Preview
            options={previewOptions(pack.id)}
            name={pack.name}
            excluded={excluded}
            toggleItem={toggleItem}
            pending={pending}
          />
        )}
      </div>
    </li>
  )
}

function toggle(set: Set<string>, value: string, include: boolean): Set<string> {
  const next = new Set(set)
  if (include) next.add(value)
  else next.delete(value)
  return next
}

export function Packs({
  catalog,
  previewOptions,
  refreshPacks,
  reloadDownloads,
}: {
  catalog: CatalogSnapshot
  previewOptions: PreviewOptions
  refreshPacks: () => Promise<void>
  reloadDownloads: () => Promise<void>
}) {
  const groupId = useId()
  const [selected, setSelected] = useState(new Set<string>())
  const [excluded, setExcluded] = useState(new Set<string>())
  const { categories, source, fetched_at_ms, warnings, error } = catalog
  const packIds = categories.flatMap(({ packs }) =>
    packs.filter(({ id }) => selected.has(id)).map(({ id }) => id),
  )
  const refresh = useMutation({
    mutationFn: refreshPacks,
    onError: () => toast.error(t('error.generic')),
  })
  const queue = useMutation({
    mutationFn: queuePacks,
    onSuccess: ({ created, skipped }) => {
      setSelected(new Set())
      setExcluded(new Set())
      toast.success(t('models.batch.result', { created, skipped }))
      void reloadDownloads()
    },
    onError: () => toast.error(t('error.generic')),
  })

  return (
    <div className="grid gap-5">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <p className="flex flex-wrap items-baseline gap-x-2 text-label text-muted-foreground">
          <span>{t('models.catalog.source', { source: t(`models.catalog.${source}`) })}</span>
          {fetched_at_ms > 0 && <CatalogAge timestamp={fetched_at_ms} />}
        </p>
        <Button variant="outline" disabled={refresh.isPending} onClick={() => refresh.mutate()}>
          <RefreshCw data-icon="inline-start" aria-hidden="true" />
          {t('models.catalog.refresh')}
        </Button>
      </div>
      {error && (
        <Alert>
          <AlertDescription>{t('models.catalog.fallback')}</AlertDescription>
        </Alert>
      )}
      {warnings > 0 && (
        <p className="text-label text-muted-foreground">
          {t('models.catalog.warnings', { count: warnings })}
        </p>
      )}
      {categories.length === 0 ? (
        <Empty>{t('models.catalog.empty')}</Empty>
      ) : (
        <>
          <nav aria-label={t('models.catalog.categories')} className="flex flex-wrap gap-2">
            {categories.map(({ name }, index) => (
              <a
                key={name}
                href={`#${groupId}-${index}`}
                onClick={(event) => {
                  if (event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return
                  event.preventDefault()
                  document.getElementById(`${groupId}-${index}`)?.focus()
                }}
                className={buttonVariants({
                  variant: 'outline',
                  size: 'sm',
                  className: 'uppercase',
                })}
              >
                {name}
              </a>
            ))}
          </nav>
          {categories.map(({ name, packs }, index) => (
            <fieldset key={name} className="min-w-0">
              <legend className="sr-only">{name}</legend>
              <h3 id={`${groupId}-${index}`} tabIndex={-1} className="scroll-mt-24 text-row-title">
                {name}
              </h3>
              <ul className="mt-1">
                {packs.map((pack) => (
                  <Pack
                    key={pack.id}
                    pack={pack}
                    previewOptions={previewOptions}
                    checked={selected.has(pack.id)}
                    togglePack={(id, checked) =>
                      setSelected((selection) => toggle(selection, id, checked))
                    }
                    excluded={excluded}
                    toggleItem={(url, include) =>
                      setExcluded((selection) => toggle(selection, url, !include))
                    }
                    pending={queue.isPending}
                  />
                ))}
              </ul>
            </fieldset>
          ))}
          <Button
            className="justify-self-start"
            disabled={packIds.length === 0 || queue.isPending}
            onClick={() =>
              queue.mutate({ pack_ids: [...new Set(packIds)], exclude_urls: [...excluded] })
            }
          >
            {t('models.pack.downloadSelected')}
          </Button>
        </>
      )}
    </div>
  )
}
