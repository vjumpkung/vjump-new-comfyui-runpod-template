import { useMutation, useQueryClient } from '@tanstack/react-query'
import { File, Film, Image, Music } from 'lucide-react'
import { useState } from 'react'
import { toast } from 'sonner'

import type { OutputFile } from '@/shared/api/contracts/OutputFile'
import type { OutputPage } from '@/shared/api/contracts/OutputPage'
import { deleteOutput, outputFileUrl, outputThumbUrl } from '@/shared/api/files'
import { t } from '@/shared/i18n/t'
import { formatBytes, formatDateTime } from '@/shared/lib/format'
import { Button, buttonVariants } from '@/shared/ui/button'
import { ConfirmAction } from '@/shared/ui/confirm-action'
import {
  Dialog,
  DialogClose,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from '@/shared/ui/dialog'
import { Empty } from '@/shared/ui/empty'

const icons = { image: Image, video: Film, audio: Music, other: File }

function Thumbnail({ file }: { file: OutputFile }) {
  const [failed, setFailed] = useState(false)
  const Icon = icons[file.kind]
  if (!failed && file.kind !== 'other') {
    return (
      <img
        src={outputThumbUrl(file.path)}
        alt=""
        loading="lazy"
        className="aspect-square w-full object-cover"
        onError={() => setFailed(true)}
      />
    )
  }
  return (
    <span className="grid aspect-square w-full place-items-center bg-muted">
      <Icon aria-hidden="true" />
    </span>
  )
}

function PreviewBody({ file }: { file: OutputFile }) {
  const src = outputFileUrl(file.path)
  switch (file.kind) {
    case 'image':
      return (
        <img className="mx-auto max-h-[60vh] max-w-full object-contain" src={src} alt={file.name} />
      )
    case 'video':
      return (
        <video
          className="mx-auto max-h-[60vh] w-full"
          aria-label={file.name}
          controls
          preload="metadata"
          src={src}
        />
      )
    case 'audio':
      return (
        <audio className="w-full" aria-label={file.name} controls preload="metadata" src={src} />
      )
    default:
      return <Empty>{t('outputs.previewUnavailable')}</Empty>
  }
}

export function Gallery({
  data,
  page,
  selectPage,
}: {
  data: OutputPage
  page: number
  selectPage: (page: number) => void
}) {
  const [preview, setPreview] = useState<OutputFile>()
  const [target, setTarget] = useState<OutputFile>()
  const client = useQueryClient()
  const deletion = useMutation({
    mutationFn: deleteOutput,
    onSuccess: async () => {
      setTarget(undefined)
      if (data.items.length === 1 && page > 1) selectPage(page - 1)
      await client.invalidateQueries({ queryKey: ['outputs'] })
      toast.success(t('outputs.deleted'))
    },
    onError: () => toast.error(t('error.generic')),
  })

  return (
    <>
      {data.items.length === 0 ? (
        <Empty>{t('outputs.empty')}</Empty>
      ) : (
        <ul className="grid grid-cols-2 gap-3 sm:grid-cols-3 md:grid-cols-4">
          {data.items.map((file) => (
            <li key={file.path} className="min-w-0 overflow-hidden rounded-xl border bg-card">
              <button
                type="button"
                className="grid w-full cursor-pointer text-left"
                onClick={() => setPreview(file)}
              >
                <Thumbnail key={file.mtime_ms} file={file} />
                <span className="truncate px-3 pt-2 text-control" title={file.path}>
                  {file.name}
                </span>
              </button>
              <div className="flex flex-wrap gap-1 px-2 pb-2">
                <a
                  href={outputFileUrl(file.path)}
                  download={file.name}
                  className={buttonVariants({ variant: 'ghost', size: 'sm' })}
                  aria-label={t('outputs.downloadNamed', { name: file.name })}
                >
                  {t('common.download')}
                </a>
                <Button
                  variant="ghost"
                  size="sm"
                  aria-label={t('outputs.deleteNamed', { name: file.name })}
                  onClick={() => setTarget(file)}
                >
                  {t('common.delete')}
                </Button>
              </div>
            </li>
          ))}
        </ul>
      )}
      {(data.total_pages > 1 || page > 1) && (
        <div className="flex flex-wrap items-center justify-center gap-3">
          <Button variant="outline" disabled={page <= 1} onClick={() => selectPage(page - 1)}>
            {t('common.previous')}
          </Button>
          <span className="text-label" role="status">
            {t('outputs.page', { page, total: Math.max(page, data.total_pages) })}
          </span>
          <Button
            variant="outline"
            disabled={page >= data.total_pages}
            onClick={() => selectPage(page + 1)}
          >
            {t('common.next')}
          </Button>
        </div>
      )}
      <Dialog
        open={preview !== undefined}
        onOpenChange={(open) => {
          if (!open) setPreview(undefined)
        }}
      >
        <DialogContent
          className="max-h-[calc(100%-2rem)] overflow-auto sm:max-w-3xl"
          showCloseButton={false}
        >
          {preview && (
            <>
              <DialogHeader>
                <DialogTitle className="wrap-anywhere">{preview.path}</DialogTitle>
                <DialogDescription>
                  {formatBytes(preview.size)} · {formatDateTime(preview.mtime_ms)}
                </DialogDescription>
              </DialogHeader>
              <PreviewBody file={preview} />
              <DialogFooter>
                <a
                  href={outputFileUrl(preview.path)}
                  download={preview.name}
                  className={buttonVariants({ variant: 'outline' })}
                >
                  {t('common.download')}
                </a>
                <DialogClose render={<Button />}>{t('common.close')}</DialogClose>
              </DialogFooter>
            </>
          )}
        </DialogContent>
      </Dialog>
      <ConfirmAction
        open={target !== undefined}
        title={t('files.confirmDelete', { name: target?.path ?? '' })}
        description={t('files.deletePermanent')}
        confirmLabel={t('common.delete')}
        cancelLabel={t('common.cancel')}
        pending={deletion.isPending}
        close={() => setTarget(undefined)}
        confirm={() => {
          if (target) deletion.mutate(target.path)
        }}
      />
    </>
  )
}
