import { useMutation } from '@tanstack/react-query'
import { Download, Upload } from 'lucide-react'
import { useId, useState } from 'react'
import { toast } from 'sonner'

import { downloadExportUrl, importDownloads } from '@/shared/api/models'
import { t } from '@/shared/i18n/t'
import { pickJsonFile } from '@/shared/lib/browser-files'
import { Button, buttonVariants } from '@/shared/ui/button'
import { Field, FieldGroup, FieldLabel } from '@/shared/ui/field'
import { Input } from '@/shared/ui/input'

import { downloadUrl, parseResourceList } from './model-input'

export function ImportExport({ reloadDownloads }: { reloadDownloads: () => Promise<void> }) {
  const id = useId()
  const [url, setUrl] = useState('')
  const [reading, setReading] = useState(false)
  const importing = useMutation({
    mutationFn: importDownloads,
    onSuccess: ({ created, skipped }) => {
      toast.success(t('models.batch.result', { created, skipped }))
      void reloadDownloads()
    },
    onError: () => toast.error(t('models.import.failed')),
  })
  const pending = reading || importing.isPending

  async function importFile(file: File) {
    setReading(true)
    try {
      const items = parseResourceList(await file.text())
      if (items) importing.mutate({ items })
      else toast.error(t('models.import.invalidFile'))
    } catch {
      toast.error(t('models.import.invalidFile'))
    } finally {
      setReading(false)
    }
  }

  return (
    <div className="grid gap-4">
      <form
        className="flex flex-wrap items-end gap-2"
        onSubmit={(event) => {
          event.preventDefault()
          if (downloadUrl(url) && !pending) importing.mutate({ url: url.trim() })
        }}
      >
        <FieldGroup className="min-w-48 flex-1">
          <Field>
            <FieldLabel htmlFor={id}>{t('models.import.url')}</FieldLabel>
            <Input
              id={id}
              type="url"
              value={url}
              onChange={(event) => setUrl(event.target.value)}
            />
          </Field>
        </FieldGroup>
        <Button type="submit" disabled={pending || !downloadUrl(url)}>
          {t('models.import.submitUrl')}
        </Button>
      </form>
      <div className="flex flex-wrap items-center gap-2">
        <Button
          variant="outline"
          disabled={pending}
          onClick={() => pickJsonFile((file) => void importFile(file))}
        >
          <Upload data-icon="inline-start" aria-hidden="true" />
          {t('models.import.file')}
        </Button>
        <a
          href={downloadExportUrl}
          download
          onClick={(event) => {
            event.currentTarget.download = `export-download-list-${new Date().toISOString()}.json`
          }}
          className={buttonVariants({ variant: 'outline' })}
        >
          <Download data-icon="inline-start" aria-hidden="true" />
          {t('models.export')}
        </a>
      </div>
    </div>
  )
}
