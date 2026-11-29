import { useId, useState } from 'react'
import { toast } from 'sonner'

import type { CredentialKind } from '@/shared/api/contracts/CredentialKind'
import type { CredentialsPresence } from '@/shared/api/contracts/CredentialsPresence'
import type { PresenceState } from '@/shared/api/contracts/PresenceState'
import { clearCredential, saveCredential, testCredential } from '@/shared/api/credentials'
import { t } from '@/shared/i18n/t'
import { Badge } from '@/shared/ui/badge'
import { Button } from '@/shared/ui/button'
import { Field, FieldGroup, FieldLabel } from '@/shared/ui/field'
import { Input } from '@/shared/ui/input'

function CredentialRow({
  kind,
  state,
  reload,
}: {
  kind: CredentialKind
  state: PresenceState
  reload: () => Promise<void>
}) {
  const id = useId()
  const [pending, setPending] = useState(false)
  const provider = t(`models.provider.${kind}`)

  async function test() {
    setPending(true)
    try {
      const { result } = await testCredential(kind)
      const report = result === 'ok' ? toast.success : toast.error
      report(t(`settings.credentials.test.${result}`))
    } catch {
      toast.error(t('error.generic'))
    } finally {
      setPending(false)
    }
  }

  async function change(form: HTMLFormElement, value?: string) {
    setPending(true)
    form.reset()
    try {
      if (value === undefined) await clearCredential(kind)
      else await saveCredential(kind, { value })
      await reload()
      toast.success(
        t(value === undefined ? 'settings.credentials.cleared' : 'settings.credentials.saved'),
      )
    } catch {
      toast.error(
        t(
          value === undefined
            ? 'settings.credentials.clearFailed'
            : 'settings.credentials.saveFailed',
        ),
      )
    } finally {
      setPending(false)
    }
  }

  return (
    <form
      aria-labelledby={`${id}-heading`}
      className="grid gap-3 border-b pb-5 last:border-b-0 last:pb-0"
      onSubmit={(event) => {
        event.preventDefault()
        const value = new FormData(event.currentTarget).get('token')
        if (!pending && typeof value === 'string' && value.length > 0)
          void change(event.currentTarget, value)
      }}
    >
      <div className="flex flex-wrap items-center gap-2">
        <h3 id={`${id}-heading`} className="text-row-title">
          {provider}
        </h3>
        <Badge variant={state === 'unset' ? 'outline' : 'secondary'}>
          {t(`settings.credentials.${state}`)}
        </Badge>
      </div>
      <div className="flex flex-wrap items-end gap-2">
        <FieldGroup className="min-w-48 flex-1">
          <Field>
            <FieldLabel htmlFor={id}>{t('settings.credentials.token', { provider })}</FieldLabel>
            <Input
              id={id}
              name="token"
              type="password"
              autoComplete="off"
              maxLength={512}
              required
              disabled={pending}
            />
          </Field>
        </FieldGroup>
        <Button type="submit" disabled={pending}>
          {t('settings.credentials.save')}
        </Button>
        <Button
          type="button"
          variant="outline"
          disabled={pending || state === 'unset'}
          onClick={() => void test()}
        >
          {t('settings.credentials.test')}
        </Button>
        <Button
          variant="outline"
          disabled={pending || state === 'unset'}
          onClick={(event) => {
            const form = event.currentTarget.form
            if (form) void change(form)
          }}
        >
          {t('settings.credentials.clear')}
        </Button>
      </div>
    </form>
  )
}

export function Credentials({
  presence,
  reload,
}: {
  presence: CredentialsPresence
  reload: () => Promise<void>
}) {
  return (
    <div className="grid gap-5">
      <CredentialRow kind="civitai" state={presence.civitai.state} reload={reload} />
      <CredentialRow kind="huggingface" state={presence.huggingface.state} reload={reload} />
    </div>
  )
}
