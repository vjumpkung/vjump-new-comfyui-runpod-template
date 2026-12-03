import { useMutation } from '@tanstack/react-query'
import { toast } from 'sonner'

import type { SystemVersions } from '@/shared/api/contracts/SystemVersions'
import { diagnosticsUrl, logout, setBandwidthLimit } from '@/shared/api/settings'
import { useLocale } from '@/shared/i18n/locale'
import { t } from '@/shared/i18n/t'
import { useThemeStore } from '@/shared/lib/theme'
import { Button, buttonVariants } from '@/shared/ui/button'
import { Field, FieldGroup, FieldLabel } from '@/shared/ui/field'
import { Input } from '@/shared/ui/input'
import { RadioGroup, RadioGroupItem } from '@/shared/ui/radio-group'

const themeChoices = ['light', 'dark', 'system'] as const
const aboutLinks = [
  { label: 'settings.report', href: 'https://www.facebook.com/pixellatent/' },
  { label: 'settings.donate', href: 'https://ko-fi.com/vjumpkung' },
] as const
const tutorialLinks = {
  en: 'https://vjump.dev/blog/tutorial/comfyui-runpod-resource-manager-en',
  th: 'https://vjump.dev/blog/tutorial/comfyui-runpod-resource-manager',
} as const

export function Appearance() {
  const override = useThemeStore((state) => state.override)
  const setTheme = useThemeStore((state) => state.setTheme)

  return (
    <RadioGroup
      aria-label={t('settings.appearance')}
      value={override ?? 'system'}
      onValueChange={(value: unknown) => {
        if (value === 'light' || value === 'dark' || value === 'system')
          setTheme(value === 'system' ? null : value)
      }}
    >
      {themeChoices.map((theme) => (
        <label key={theme} className="flex min-h-10 w-fit cursor-pointer items-center gap-3">
          <RadioGroupItem value={theme} aria-label={t(`settings.${theme}`)} />
          <span className="text-control">{t(`settings.${theme}`)}</span>
        </label>
      ))}
    </RadioGroup>
  )
}

export function Language() {
  const locale = useLocale((state) => state.locale)
  const setLocale = useLocale((state) => state.setLocale)
  return (
    <RadioGroup
      aria-label={t('settings.language')}
      value={locale}
      onValueChange={(value: unknown) => {
        if (value === 'en' || value === 'th') setLocale(value)
      }}
    >
      <label lang="en" className="flex min-h-10 w-fit cursor-pointer items-center gap-3">
        <RadioGroupItem value="en" aria-label={t('settings.language.en')} />
        <span className="text-control">{t('settings.language.en')}</span>
      </label>
      <label lang="th" className="flex min-h-10 w-fit cursor-pointer items-center gap-3">
        <RadioGroupItem value="th" aria-label={t('settings.language.th')} />
        <span className="text-control">{t('settings.language.th')}</span>
      </label>
    </RadioGroup>
  )
}

export function Access({ enabled }: { enabled: boolean }) {
  const session = useMutation({
    mutationFn: logout,
    onSuccess: () => window.location.assign('/login'),
    onError: () => toast.error(t('error.generic')),
  })
  return (
    <div className="flex flex-wrap items-center gap-3">
      <p>{t(enabled ? 'settings.access.enabled' : 'settings.access.disabled')}</p>
      {enabled && (
        <Button variant="outline" disabled={session.isPending} onClick={() => session.mutate()}>
          {t('settings.access.logout')}
        </Button>
      )}
    </div>
  )
}

export function Bandwidth({ limit, reload }: { limit: number; reload: () => Promise<void> }) {
  const save = useMutation({
    mutationFn: setBandwidthLimit,
    onSuccess: async () => {
      await reload()
      toast.success(t('settings.bandwidth.saved'))
    },
    onError: () => toast.error(t('error.generic')),
  })
  return (
    <form
      className="flex flex-wrap items-end gap-2"
      onSubmit={(event) => {
        event.preventDefault()
        const field = new FormData(event.currentTarget).get('bandwidth')
        if (typeof field === 'string') save.mutate(Number(field))
      }}
    >
      <FieldGroup className="min-w-48 flex-1">
        <Field>
          <FieldLabel htmlFor="bandwidth-limit">{t('settings.bandwidth.label')}</FieldLabel>
          <Input
            key={limit}
            id="bandwidth-limit"
            name="bandwidth"
            type="number"
            min={0}
            max={Number.MAX_SAFE_INTEGER}
            step={1}
            required
            disabled={save.isPending}
            defaultValue={limit}
            aria-describedby="bandwidth-description"
          />
          <p id="bandwidth-description" className="text-label text-muted-foreground">
            {t('settings.bandwidth.hint')}
          </p>
        </Field>
      </FieldGroup>
      <Button type="submit" disabled={save.isPending}>
        {t('settings.credentials.save')}
      </Button>
    </form>
  )
}

export function About({ versions }: { versions?: SystemVersions }) {
  const locale = useLocale((state) => state.locale)
  const links = [
    ...aboutLinks,
    { label: 'settings.tutorial', href: tutorialLinks[locale] },
  ] as const
  const fields = [
    ['settings.managerVersion', versions?.manager],
    ['settings.managerCommit', versions?.commit],
    ['settings.imageTag', versions?.image_tag],
    ['settings.comfyCommit', versions?.comfyui_commit],
    ['settings.secure', t(window.isSecureContext ? 'settings.secure.yes' : 'settings.secure.no')],
  ] as const

  return (
    <>
      <dl className="grid gap-4 sm:grid-cols-2">
        {fields.map(([label, value]) => (
          <div key={label} className="min-w-0">
            <dt className="text-label text-muted-foreground">{t(label)}</dt>
            <dd className="text-body-ui wrap-anywhere">{value || t('common.unavailable')}</dd>
          </div>
        ))}
      </dl>
      <ul className="mt-2 flex flex-wrap gap-x-5 gap-y-1">
        {links.map(({ label, href }) => (
          <li key={label}>
            <a
              className="inline-flex min-h-10 items-center text-control text-pink-ink underline underline-offset-4"
              href={href}
              target="_blank"
              rel="noopener"
            >
              {t(label)}
            </a>
          </li>
        ))}
      </ul>
      <a
        className={buttonVariants({ className: 'w-fit', variant: 'outline' })}
        href={diagnosticsUrl}
        download
      >
        {t('settings.diagnostics.download')}
      </a>
    </>
  )
}
