import { useId, useState } from 'react'
import { toast } from 'sonner'

import type { CredentialKind } from '@/shared/api/contracts/CredentialKind'
import { saveCredential } from '@/shared/api/credentials'
import { t } from '@/shared/i18n/t'
import { Button } from '@/shared/ui/button'
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogTitle,
} from '@/shared/ui/dialog'
import { Field, FieldGroup, FieldLabel } from '@/shared/ui/field'
import { Input } from '@/shared/ui/input'

import { useTokenPrompts } from './token-prompts'

const tokenLinks: Record<CredentialKind, string> = {
  civitai: 'https://civitai.com/user/account',
  huggingface: 'https://huggingface.co/settings/tokens',
}

export function TokenDialog({
  reloadSettings,
  suspended,
}: {
  reloadSettings: () => Promise<void>
  suspended: boolean
}) {
  const prompt = useTokenPrompts((state) => state.prompts[0])
  const dismiss = useTokenPrompts((state) => state.dismiss)
  const [saving, setSaving] = useState(false)
  const id = useId()
  const provider = prompt?.provider
  const providerLabel = provider ? t(`models.provider.${provider}`) : ''

  async function save(kind: CredentialKind, value: string) {
    setSaving(true)
    try {
      await saveCredential(kind, { value })
    } catch {
      toast.error(t('settings.credentials.saveFailed'))
      return
    } finally {
      setSaving(false)
    }
    void reloadSettings()
    const retries = dismiss(kind)
    toast.success(t('settings.credentials.saved'))
    for (const { run } of retries) {
      try {
        await run()
      } catch {
        toast.error(t('models.token.retryFailed'))
      }
    }
  }

  return (
    <Dialog
      open={Boolean(prompt) && !suspended}
      onOpenChange={(open) => {
        if (!open && provider && !saving) dismiss(provider)
      }}
    >
      <DialogContent showCloseButton={false}>
        <DialogTitle>{t('models.token.title', { provider: providerLabel })}</DialogTitle>
        <DialogDescription>
          {prompt && t(`models.token.${prompt.reason}`, { provider: providerLabel })}
          {provider && (
            <>
              {' '}
              <a href={tokenLinks[provider]} target="_blank" rel="noopener noreferrer">
                {t('models.token.link', { provider: providerLabel })}
              </a>
            </>
          )}
        </DialogDescription>
        <form
          key={provider}
          className="grid gap-4"
          onSubmit={(event) => {
            event.preventDefault()
            const form = event.currentTarget
            const value = new FormData(form).get('token')
            if (provider && !saving && typeof value === 'string' && value.length > 0) {
              form.reset()
              void save(provider, value)
            }
          }}
        >
          <FieldGroup>
            <Field>
              <FieldLabel htmlFor={id}>
                {t('settings.credentials.token', { provider: providerLabel })}
              </FieldLabel>
              <Input
                id={id}
                name="token"
                type="password"
                autoComplete="off"
                maxLength={512}
                required
                disabled={saving}
              />
            </Field>
          </FieldGroup>
          <DialogFooter>
            <Button
              variant="outline"
              disabled={saving}
              onClick={() => {
                if (provider) dismiss(provider)
              }}
            >
              {t('common.cancel')}
            </Button>
            <Button type="submit" disabled={saving}>
              {t('models.token.saveRetry')}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  )
}
