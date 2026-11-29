import { useVirtualizer } from '@tanstack/react-virtual'
import { ChevronDown, ChevronUp, Download, Eraser } from 'lucide-react'
import { useLayoutEffect, useMemo, useRef, useState } from 'react'
import { toast } from 'sonner'

import { logDownloadUrl } from '@/shared/api/manager'
import { t } from '@/shared/i18n/t'
import { Alert, AlertDescription } from '@/shared/ui/alert'
import { Button, buttonVariants } from '@/shared/ui/button'
import { Empty } from '@/shared/ui/empty'
import { Field, FieldLabel } from '@/shared/ui/field'
import { Input } from '@/shared/ui/input'
import { Section } from '@/shared/ui/section'
import { Skeleton } from '@/shared/ui/skeleton'

import { useLogStore } from './log-buffer'

const LINE_HEIGHT = 13 * 1.7

export function LogViewer({
  loading,
  failed,
  retry,
}: {
  loading: boolean
  failed: boolean
  retry: () => void
}) {
  const rows = useLogStore((state) => state.rows)
  const clear = useLogStore((state) => state.clear)
  const [follow, setFollow] = useState(true)
  const [search, setSearch] = useState('')
  const [filter, setFilter] = useState(false)
  const [selected, setSelected] = useState<number>()
  const needle = search.toLocaleLowerCase()
  const matches = useMemo(
    () => (needle ? rows.filter(({ text }) => text.toLocaleLowerCase().includes(needle)) : []),
    [needle, rows],
  )
  const displayed = filter && needle ? matches : rows
  const currentMatch = matches.findIndex(({ seq }) => seq === selected)
  const viewport = useRef<HTMLDivElement>(null)
  const previousTop = useRef(0)
  // The virtualizer owns its scroll subscriptions and exposes imperative layout state.
  // eslint-disable-next-line react-hooks/incompatible-library
  const virtualizer = useVirtualizer({
    count: displayed.length,
    getScrollElement: () => viewport.current,
    estimateSize: () => LINE_HEIGHT,
    overscan: 12,
  })

  useLayoutEffect(() => {
    const node = viewport.current
    if (node && follow) {
      node.scrollTop = node.scrollHeight
      previousTop.current = node.scrollTop
    }
  }, [follow, displayed])

  function navigateMatch(step: number) {
    if (matches.length === 0) return
    const initial = step < 0 ? matches.length - 1 : 0
    const index =
      currentMatch < 0 ? initial : (currentMatch + step + matches.length) % matches.length
    const { seq } = matches[index]
    setSelected(seq)
    setFollow(false)
    virtualizer.scrollToIndex(
      displayed.findIndex((row) => row.seq === seq),
      { align: 'center' },
    )
  }

  return (
    <Section title={t('logs.title')}>
      <div className="flex flex-wrap gap-2">
        <Button
          variant="outline"
          aria-pressed={follow}
          className={follow ? 'bg-foreground text-background hover:bg-foreground/90' : undefined}
          onClick={() => setFollow((current) => !current)}
        >
          {t('logs.follow')}
        </Button>
        <Button
          variant="outline"
          disabled={rows.length === 0}
          onClick={() => {
            clear()
            toast.success(t('logs.cleared'))
          }}
        >
          <Eraser data-icon="inline-start" aria-hidden="true" />
          {t('logs.clear')}
        </Button>
        <a
          className={buttonVariants({ variant: 'outline' })}
          href={logDownloadUrl}
          download="comfy.log"
        >
          <Download data-icon="inline-start" aria-hidden="true" />
          {t('logs.download')}
        </a>
      </div>
      <div className="flex flex-wrap items-end gap-2">
        <Field className="min-w-48 flex-1">
          <FieldLabel htmlFor="log-search">{t('logs.search')}</FieldLabel>
          <Input
            id="log-search"
            type="search"
            value={search}
            onChange={(event) => {
              setSearch(event.currentTarget.value)
              setSelected(undefined)
            }}
            onKeyDown={(event) => {
              if (event.key === 'Enter' && !event.nativeEvent.isComposing) {
                event.preventDefault()
                navigateMatch(event.shiftKey ? -1 : 1)
              }
            }}
          />
        </Field>
        <Button
          variant="outline"
          aria-pressed={filter}
          disabled={!needle}
          onClick={() => {
            setFilter(!filter)
            setSelected(undefined)
          }}
        >
          {t('logs.filter')}
        </Button>
        <Button
          variant="outline"
          size="icon"
          disabled={matches.length === 0}
          aria-label={t('logs.previousMatch')}
          onClick={() => navigateMatch(-1)}
        >
          <ChevronUp aria-hidden="true" />
        </Button>
        <Button
          variant="outline"
          size="icon"
          disabled={matches.length === 0}
          aria-label={t('logs.nextMatch')}
          onClick={() => navigateMatch(1)}
        >
          <ChevronDown aria-hidden="true" />
        </Button>
      </div>
      {needle && (
        <p role="status" className="text-label text-muted-foreground">
          {currentMatch < 0
            ? t('logs.matches', { count: matches.length })
            : t('logs.currentMatch', { index: currentMatch + 1, count: matches.length })}
        </p>
      )}
      {failed && (
        <Alert>
          <AlertDescription className="flex flex-wrap items-center gap-3">
            <span>{t('logs.loadFailed')}</span>
            <Button variant="outline" onClick={retry}>
              {t('common.retry')}
            </Button>
          </AlertDescription>
        </Alert>
      )}
      {displayed.length > 0 ? (
        <div
          role="region"
          aria-label={t('logs.title')}
          tabIndex={0}
          className="relative h-[min(50vh,32rem)] min-h-48 overflow-auto rounded-xl bg-code-bg px-3 py-2 font-mono text-code-block text-code-fg"
          ref={viewport}
          onScroll={(event) => {
            const node = event.currentTarget
            if (
              node.scrollTop < previousTop.current - 1 &&
              node.scrollTop + node.clientHeight < node.scrollHeight - 4
            )
              setFollow(false)
            previousTop.current = node.scrollTop
          }}
        >
          <div className="relative min-w-full" style={{ height: virtualizer.getTotalSize() }}>
            {virtualizer.getVirtualItems().map(({ index, start }) => (
              <div
                key={displayed[index].seq}
                className="absolute top-0 left-0 min-w-full whitespace-pre data-[match=true]:bg-primary data-[match=true]:text-ink"
                data-match={displayed[index].seq === selected}
                style={{ transform: `translateY(${start}px)` }}
              >
                {displayed[index].text || '\u00a0'}
              </div>
            ))}
          </div>
        </div>
      ) : loading ? (
        <div role="status">
          <span className="sr-only">{t('common.loading')}</span>
          <Skeleton className="h-48 bg-code-bg" aria-hidden="true" />
        </div>
      ) : (
        !failed && <Empty>{t(filter && needle ? 'logs.noMatches' : 'logs.empty')}</Empty>
      )}
    </Section>
  )
}
