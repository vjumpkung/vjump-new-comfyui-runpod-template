import type { UseQueryResult } from '@tanstack/react-query'
import type { ReactNode } from 'react'

import { t } from '@/shared/i18n/t'
import { Alert, AlertDescription } from '@/shared/ui/alert'
import { Button } from '@/shared/ui/button'
import { Empty } from '@/shared/ui/empty'
import { Skeleton } from '@/shared/ui/skeleton'

export function LoadState<T>({
  query,
  section,
  children,
}: {
  query: UseQueryResult<T>
  section: string
  children: (data: T) => ReactNode
}) {
  if (query.isError && query.data === undefined) {
    return (
      <Alert>
        <AlertDescription className="flex flex-wrap items-center gap-3">
          <span>{t('error.load', { section })}</span>
          <Button variant="outline" onClick={() => void query.refetch()}>
            {t('common.retry')}
          </Button>
        </AlertDescription>
      </Alert>
    )
  }
  if (query.data === undefined) {
    return (
      <div role="status" className="grid gap-3">
        <span className="sr-only">{t('common.loading')}</span>
        <Skeleton className="h-5 w-2/3" aria-hidden="true" />
        <Skeleton className="h-5 w-1/2" aria-hidden="true" />
      </div>
    )
  }
  return children(query.data) ?? <Empty>{t('app.empty')}</Empty>
}
