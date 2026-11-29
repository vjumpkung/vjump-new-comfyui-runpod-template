import type { RefObject } from 'react'

import type { ConflictPolicy } from '@/shared/api/contracts/ConflictPolicy'
import { t } from '@/shared/i18n/t'
import { Button } from '@/shared/ui/button'
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogTitle,
} from '@/shared/ui/dialog'

export function ConflictDialog({
  choices,
  choose,
  dismiss,
  finalFocus,
}: {
  choices?: ConflictPolicy[]
  choose: (policy: ConflictPolicy) => void
  dismiss: () => void
  finalFocus: RefObject<HTMLButtonElement | null>
}) {
  return (
    <Dialog
      open={Boolean(choices)}
      onOpenChange={(open) => {
        if (!open) dismiss()
      }}
    >
      <DialogContent showCloseButton={false} finalFocus={finalFocus}>
        <DialogTitle>{t('models.conflict.title')}</DialogTitle>
        <DialogDescription>{t('models.conflict.description')}</DialogDescription>
        <DialogFooter>
          {choices?.map((choice) => (
            <Button
              key={choice}
              variant={choice === 'overwrite' ? 'destructive' : 'outline'}
              onClick={() => choose(choice)}
              autoFocus={choice === 'skip'}
            >
              {t(`models.conflict.${choice}`)}
            </Button>
          ))}
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}
