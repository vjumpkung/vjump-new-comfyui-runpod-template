import { Combobox } from '@base-ui/react/combobox'
import { Check, ChevronDown, Link } from 'lucide-react'
import { useId, useState, type RefObject } from 'react'

import type { DownloadRequest } from '@/shared/api/contracts/DownloadRequest'
import type { ModelCategory } from '@/shared/api/contracts/ModelCategory'
import { t } from '@/shared/i18n/t'
import { Alert, AlertDescription } from '@/shared/ui/alert'
import { Badge } from '@/shared/ui/badge'
import { Button } from '@/shared/ui/button'
import { Field, FieldGroup, FieldLabel } from '@/shared/ui/field'
import { Input, inputClass } from '@/shared/ui/input'

import { downloadUrl, providerForUrl } from './model-input'

const examples = [
  'https://civitai.com/models/123',
  'https://huggingface.co/owner/model/resolve/main/model.safetensors',
  'https://drive.google.com/file/d/file-id/view',
  'https://example.com/model.safetensors',
]

export function CustomUrl({
  categories = [],
  categoriesPending,
  categoryError,
  retryCategories,
  submit,
  pending,
  submitRef,
}: {
  categories: ModelCategory[] | undefined
  categoriesPending: boolean
  categoryError: boolean
  retryCategories: () => void
  submit: (request: DownloadRequest) => void
  pending: boolean
  submitRef: RefObject<HTMLButtonElement | null>
}) {
  const id = useId()
  const [url, setUrl] = useState('')
  const [name, setName] = useState('')
  const [category, setCategory] = useState<string | null>(null)
  const parsed = downloadUrl(url)
  const choices = [
    ...categories.filter((item) => item.common),
    ...categories.filter((item) => !item.common),
  ].map((item) => item.name)
  const canSubmit = parsed && category !== null && choices.includes(category) && !pending

  return (
    <form
      className="grid gap-4"
      onSubmit={(event) => {
        event.preventDefault()
        if (canSubmit) submit({ url: url.trim(), name: name.trim() || undefined, category })
      }}
    >
      <FieldGroup>
        <Field>
          <FieldLabel htmlFor={`${id}-url`}>{t('models.custom.url')}</FieldLabel>
          <Input
            id={`${id}-url`}
            type="url"
            required
            autoComplete="off"
            value={url}
            onChange={(event) => setUrl(event.target.value)}
            aria-describedby={`${id}-provider`}
            aria-invalid={url.length > 0 && !parsed}
          />
          <div
            id={`${id}-provider`}
            className="flex flex-wrap items-center gap-2"
            aria-live="polite"
          >
            {parsed && (
              <Badge variant="secondary">{t(`models.provider.${providerForUrl(parsed)}`)}</Badge>
            )}
            {parsed?.protocol === 'http:' && (
              <span className="text-label text-pink-ink">{t('models.custom.http')}</span>
            )}
            {url.length > 0 && !parsed && (
              <span className="text-label text-pink-ink">{t('models.custom.invalidUrl')}</span>
            )}
          </div>
        </Field>
        <div className="grid gap-4 sm:grid-cols-2">
          <Field>
            <FieldLabel htmlFor={`${id}-name`}>{t('models.custom.name')}</FieldLabel>
            <Input
              id={`${id}-name`}
              value={name}
              onChange={(event) => setName(event.target.value)}
            />
          </Field>
          <Field>
            <FieldLabel htmlFor={`${id}-category`}>{t('common.category')}</FieldLabel>
            <Combobox.Root
              disabled={categoriesPending || categoryError}
              items={choices}
              value={category}
              onValueChange={setCategory}
              autoHighlight
            >
              <div className="relative">
                <Combobox.Input
                  id={`${id}-category`}
                  placeholder={t(categoriesPending ? 'common.loading' : 'models.custom.search')}
                  className={`${inputClass} pr-11`}
                />
                <Combobox.Trigger
                  aria-label={t('models.custom.openCategories')}
                  className="absolute inset-y-0 right-0 grid w-11 place-items-center rounded-lg text-muted-foreground"
                >
                  <ChevronDown className="size-4" aria-hidden="true" />
                </Combobox.Trigger>
              </div>
              <Combobox.Portal>
                <Combobox.Positioner sideOffset={4} className="isolate z-50">
                  <Combobox.Popup className="max-h-(--available-height) w-(--anchor-width) overflow-auto rounded-lg border bg-popover p-1 text-popover-foreground shadow-md">
                    <Combobox.Empty className="px-3 py-2 text-label text-muted-foreground empty:hidden">
                      {t('models.custom.noCategories')}
                    </Combobox.Empty>
                    <Combobox.List>
                      {(item: string) => (
                        <Combobox.Item
                          key={item}
                          value={item}
                          className="flex min-h-9 cursor-default items-center justify-between gap-2 rounded-md px-3 text-control data-highlighted:bg-accent data-highlighted:text-accent-foreground"
                        >
                          {item}
                          <Combobox.ItemIndicator>
                            <Check className="size-4" aria-hidden="true" />
                          </Combobox.ItemIndicator>
                        </Combobox.Item>
                      )}
                    </Combobox.List>
                  </Combobox.Popup>
                </Combobox.Positioner>
              </Combobox.Portal>
            </Combobox.Root>
            {categoryError && (
              <Alert>
                <AlertDescription className="flex flex-wrap items-center gap-3">
                  {t('error.load', { section: t('common.category') })}
                  <Button type="button" variant="outline" onClick={retryCategories}>
                    {t('common.retry')}
                  </Button>
                </AlertDescription>
              </Alert>
            )}
          </Field>
        </div>
      </FieldGroup>
      <Button ref={submitRef} type="submit" disabled={!canSubmit} className="justify-self-start">
        <Link data-icon="inline-start" aria-hidden="true" />
        {t('models.custom.queue')}
      </Button>
      <details className="text-label text-muted-foreground">
        <summary className="w-fit cursor-pointer">{t('models.custom.examples')}</summary>
        <ul className="mt-2 grid gap-1 font-mono">
          {examples.map((example) => (
            <li className="wrap-anywhere" key={example}>
              {example}
            </li>
          ))}
        </ul>
      </details>
    </form>
  )
}
