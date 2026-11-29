import { Plus, X } from 'lucide-react'
import { useId, useState, type FormEvent } from 'react'
import { toast } from 'sonner'

import { t } from '@/shared/i18n/t'
import { Alert, AlertDescription } from '@/shared/ui/alert'
import { Button } from '@/shared/ui/button'
import { Empty } from '@/shared/ui/empty'
import { Field, FieldLabel } from '@/shared/ui/field'

import { splitNodeLines, validateNodeUrls } from './node-input'
import { submitFailure } from './submit-failure'

const columns = [
  ['nodes.install.url', 'w-auto'],
  ['nodes.install.status', 'w-3/8'],
  ['nodes.install.actions', 'w-24'],
] as const

export function InstallForm({
  submit,
  active,
}: {
  submit: (urls: string[]) => Promise<void>
  /** Items finished out of all items of the job that is queued or running, if any. */
  active?: { done: number; total: number }
}) {
  const id = useId()
  const [text, setText] = useState('')
  const [pending, setPending] = useState<string[]>([])
  const [rejected, setRejected] = useState<Map<string, string>>(new Map())
  const [submitting, setSubmitting] = useState(false)
  const entries = validateNodeUrls(pending)
  const ready = entries
    .filter(({ url, error }) => !error && !rejected.has(url))
    .map(({ url }) => url)
  const progress = active ?? (submitting ? { done: 0, total: ready.length } : undefined)

  function add(event: FormEvent) {
    event.preventDefault()
    const lines = splitNodeLines(text)
    if (lines.length === 0) return
    setPending((current) => [...current, ...lines])
    setText('')
  }

  function remove(index: number) {
    const url = pending[index]
    setPending((current) => current.filter((_, position) => position !== index))
    setRejected((current) => new Map([...current].filter(([rejectedUrl]) => rejectedUrl !== url)))
  }

  async function install() {
    const urls = ready
    setSubmitting(true)
    try {
      await submit(urls)
      setPending((current) => current.filter((url) => !urls.includes(url)))
    } catch (error) {
      const failure = submitFailure(error)
      if (failure.kind === 'invalid' && failure.rows.size > 0) {
        const messages = [...failure.rows].flatMap(([index, message]) =>
          index < urls.length ? [[urls[index], message] as const] : [],
        )
        setRejected((current) => new Map([...current, ...messages]))
      } else {
        toast.error(
          t(
            failure.kind === 'busy'
              ? 'error.busy'
              : failure.kind === 'invalid'
                ? 'nodes.install.rejected'
                : 'error.generic',
          ),
        )
      }
    } finally {
      setSubmitting(false)
    }
  }

  return (
    <div className="grid gap-4">
      <Alert role="note">
        <AlertDescription>{t('nodes.install.warning')}</AlertDescription>
      </Alert>
      <form className="grid gap-4" onSubmit={add}>
        <Field>
          <FieldLabel htmlFor={`${id}-urls`}>{t('nodes.install.urls')}</FieldLabel>
          <textarea
            id={`${id}-urls`}
            rows={4}
            spellCheck={false}
            autoComplete="off"
            autoCapitalize="off"
            placeholder="https://github.com/owner/repository"
            value={text}
            onChange={(event) => setText(event.target.value)}
            aria-describedby={`${id}-hint`}
            className="min-h-28 w-full min-w-0 rounded-lg border border-input bg-card px-3 py-2 font-mono text-base text-foreground placeholder:text-muted-foreground focus:border-ring sm:text-code-block"
          />
          <p id={`${id}-hint`} className="text-label text-muted-foreground">
            {t('nodes.install.hint')}
          </p>
        </Field>
        <Button
          type="submit"
          variant="outline"
          disabled={text.trim() === ''}
          className="justify-self-start"
        >
          <Plus data-icon="inline-start" aria-hidden="true" />
          {t('nodes.install.add')}
        </Button>
      </form>
      {entries.length === 0 ? (
        <Empty>{t('nodes.install.empty')}</Empty>
      ) : (
        <div
          role="region"
          tabIndex={0}
          aria-label={t('nodes.install.pending')}
          className="min-w-0 overflow-x-auto rounded-lg border"
        >
          <table className="w-full min-w-[28rem] table-fixed text-left">
            <thead className="bg-secondary text-secondary-foreground">
              <tr>
                {columns.map(([label, width]) => (
                  <th scope="col" key={label} className={`px-3 py-2 text-label ${width}`}>
                    {t(label)}
                  </th>
                ))}
              </tr>
            </thead>
            <tbody>
              {entries.map(({ url, error }, index) => {
                const problem = error ? t(`nodes.error.${error}`) : rejected.get(url)
                return (
                  <tr key={`${index}:${url}`} className="border-b align-top last:border-b-0">
                    <th
                      scope="row"
                      className="px-3 py-3 text-left font-mono text-code-block font-normal wrap-anywhere"
                    >
                      {url}
                    </th>
                    <td
                      className={`px-3 py-3 text-label wrap-anywhere ${problem ? 'text-pink-ink' : 'text-muted-foreground'}`}
                    >
                      {problem ?? t('nodes.install.ready')}
                    </td>
                    <td className="p-2">
                      <Button
                        type="button"
                        size="icon-sm"
                        variant="ghost"
                        aria-label={t('nodes.install.remove', { url })}
                        onClick={() => remove(index)}
                      >
                        <X aria-hidden="true" />
                      </Button>
                    </td>
                  </tr>
                )
              })}
            </tbody>
          </table>
        </div>
      )}
      <Button
        type="button"
        disabled={ready.length === 0 || progress !== undefined}
        onClick={() => void install()}
        className="justify-self-start"
      >
        {progress
          ? t('nodes.install.running', { done: progress.done, total: progress.total })
          : t('nodes.install.submit')}
      </Button>
    </div>
  )
}
