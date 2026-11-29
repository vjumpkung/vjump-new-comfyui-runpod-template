import { useMutation, useQueryClient } from '@tanstack/react-query'
import { useState } from 'react'
import { toast } from 'sonner'

import type { ModelFile } from '@/shared/api/contracts/ModelFile'
import { deleteModel, renameModel } from '@/shared/api/files'
import { ApiError } from '@/shared/api/http'
import { t } from '@/shared/i18n/t'
import { formatBytes, formatDateTime } from '@/shared/lib/format'
import { Button } from '@/shared/ui/button'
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
import { Field, FieldGroup, FieldLabel } from '@/shared/ui/field'
import { Input } from '@/shared/ui/input'

export function ModelLibrary({ files, category }: { files: ModelFile[]; category: string }) {
  const [target, setTarget] = useState<{ action: 'rename' | 'delete'; name: string }>()
  const client = useQueryClient()
  const change = useMutation({
    mutationFn: async ({ name, newName }: { name: string; newName?: string }) => {
      if (newName === undefined) await deleteModel(category, name)
      else await renameModel({ category, name, new_name: newName })
    },
    onSuccess: async (_, { newName }) => {
      setTarget(undefined)
      await client.invalidateQueries({ queryKey: ['library', category] })
      toast.success(t(newName === undefined ? 'library.deleted' : 'library.renamed'))
    },
    onError: (error) =>
      toast.error(
        t(error instanceof ApiError && error.status === 409 ? 'library.conflict' : 'error.generic'),
      ),
  })

  return (
    <>
      {files.length === 0 ? (
        <Empty>{t('library.empty')}</Empty>
      ) : (
        <ul className="divide-y">
          {files.map(({ name, size, mtime_ms }) => (
            <li key={name} className="flex flex-wrap items-center justify-between gap-2 py-2">
              <div className="min-w-0">
                <p className="text-control wrap-anywhere">{name}</p>
                <p className="text-label text-muted-foreground">
                  {formatBytes(size)} · {formatDateTime(mtime_ms)}
                </p>
              </div>
              <div className="flex flex-wrap gap-1">
                <Button
                  variant="ghost"
                  aria-label={t('library.renameNamed', { name })}
                  onClick={() => setTarget({ action: 'rename', name })}
                >
                  {t('common.rename')}
                </Button>
                <Button
                  variant="ghost"
                  aria-label={t('outputs.deleteNamed', { name })}
                  onClick={() => setTarget({ action: 'delete', name })}
                >
                  {t('common.delete')}
                </Button>
              </div>
            </li>
          ))}
        </ul>
      )}
      <Dialog
        open={target?.action === 'rename'}
        onOpenChange={(open) => {
          if (!open && !change.isPending) setTarget(undefined)
        }}
      >
        <DialogContent showCloseButton={false}>
          <form
            className="grid gap-4"
            onSubmit={(event) => {
              event.preventDefault()
              const newName = new FormData(event.currentTarget).get('new-name')
              if (target && typeof newName === 'string' && newName.trim())
                change.mutate({ name: target.name, newName: newName.trim() })
            }}
          >
            <DialogHeader>
              <DialogTitle>{t('library.rename.title')}</DialogTitle>
              <DialogDescription className="wrap-anywhere">{target?.name}</DialogDescription>
            </DialogHeader>
            <FieldGroup>
              <Field>
                <FieldLabel htmlFor="library-new-name">{t('library.rename.newName')}</FieldLabel>
                <Input
                  id="library-new-name"
                  name="new-name"
                  key={target?.name}
                  defaultValue={target?.name.split('/').at(-1)}
                  required
                  disabled={change.isPending}
                />
              </Field>
            </FieldGroup>
            <DialogFooter>
              <DialogClose render={<Button variant="outline" disabled={change.isPending} />}>
                {t('common.cancel')}
              </DialogClose>
              <Button type="submit" disabled={change.isPending}>
                {t('common.rename')}
              </Button>
            </DialogFooter>
          </form>
        </DialogContent>
      </Dialog>
      <ConfirmAction
        open={target?.action === 'delete'}
        title={t('files.confirmDelete', { name: target?.name ?? '' })}
        description={t('files.deletePermanent')}
        confirmLabel={t('common.delete')}
        cancelLabel={t('common.cancel')}
        pending={change.isPending}
        close={() => setTarget(undefined)}
        confirm={() => {
          if (target) change.mutate({ name: target.name })
        }}
      />
    </>
  )
}
