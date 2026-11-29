import { useQuery } from '@tanstack/react-query'
import { Download } from 'lucide-react'
import { useState } from 'react'

import { Gallery } from '@/features/outputs/gallery'
import { listOutputs, outputsZipUrl } from '@/shared/api/files'
import { t } from '@/shared/i18n/t'
import { buttonVariants } from '@/shared/ui/button'
import { Section } from '@/shared/ui/section'

import { LoadState } from './shell/load-state'

export function OutputsPage() {
  const [page, setPage] = useState(1)
  const outputs = useQuery({
    queryKey: ['outputs', page],
    queryFn: ({ signal }) => listOutputs(page, signal),
  })

  return (
    <>
      <a className={buttonVariants({ className: 'w-fit' })} href={outputsZipUrl} download>
        <Download data-icon="inline-start" aria-hidden="true" />
        {t('outputs.zip')}
      </a>
      <Section title={t('outputs.gallery')}>
        <LoadState query={outputs} section={t('outputs.gallery')}>
          {(data) => <Gallery data={data} page={page} selectPage={setPage} />}
        </LoadState>
      </Section>
    </>
  )
}
