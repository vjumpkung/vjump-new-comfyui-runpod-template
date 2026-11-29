import type { SystemVersions } from '@/shared/api/contracts/SystemVersions'
import { t } from '@/shared/i18n/t'
import { useThemeStore } from '@/shared/lib/theme'
import { RadioGroup, RadioGroupItem } from '@/shared/ui/radio-group'

const themeChoices = ['light', 'dark', 'system'] as const
const aboutLinks = [
  { label: 'settings.report', href: 'https://www.facebook.com/pixellatent/' },
  { label: 'settings.donate', href: 'https://ko-fi.com/vjumpkung' },
  { label: 'settings.tutorial', href: 'https://vjump.dev/blog/tutorial/run-comfyui-using-runpod' },
] as const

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

export function About({ versions }: { versions?: SystemVersions }) {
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
            <dd className="text-body-ui wrap-anywhere">{value || t('app.unknown')}</dd>
          </div>
        ))}
      </dl>
      <ul className="mt-2 flex flex-wrap gap-x-5 gap-y-1">
        {aboutLinks.map(({ label, href }) => (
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
    </>
  )
}
