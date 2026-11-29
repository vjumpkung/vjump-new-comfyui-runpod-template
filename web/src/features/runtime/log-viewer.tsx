import { useVirtualizer } from '@tanstack/react-virtual'
import { Download, Eraser } from 'lucide-react'
import { useLayoutEffect, useRef, useState } from 'react'
import { toast } from 'sonner'

import { logDownloadUrl } from '@/shared/api/manager'
import { t } from '@/shared/i18n/t'
import { Alert, AlertDescription } from '@/shared/ui/alert'
import { Button, buttonVariants } from '@/shared/ui/button'
import { Empty } from '@/shared/ui/empty'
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
  const viewport = useRef<HTMLDivElement>(null)
  const previousTop = useRef(0)
  // The virtualizer owns its scroll subscriptions and exposes imperative layout state.
  // eslint-disable-next-line react-hooks/incompatible-library
  const virtualizer = useVirtualizer({
    count: rows.length,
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
  }, [follow, rows])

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
      {failed && (
        <Alert>
          <AlertDescription className="flex flex-wrap items-center gap-3">
            <span>{t('logs.loadFailed')}</span>
            <Button variant="outline" onClick={retry}>
              {t('app.retry')}
            </Button>
          </AlertDescription>
        </Alert>
      )}
      {rows.length > 0 ? (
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
                key={rows[index].seq}
                className="absolute top-0 left-0 min-w-full whitespace-pre"
                style={{ transform: `translateY(${start}px)` }}
              >
                {rows[index].text || '\u00a0'}
              </div>
            ))}
          </div>
        </div>
      ) : loading ? (
        <div role="status">
          <span className="sr-only">{t('app.loading')}</span>
          <Skeleton className="h-48 bg-code-bg" aria-hidden="true" />
        </div>
      ) : (
        !failed && <Empty>{t('logs.empty')}</Empty>
      )}
    </Section>
  )
}
