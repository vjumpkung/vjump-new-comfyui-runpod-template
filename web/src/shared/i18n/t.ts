import { useLocale } from './locale'
import translations from './translations.json'

export type MessageKey = keyof typeof translations.en

export function t(key: MessageKey, values: Record<string, string | number> = {}): string {
  const catalog: Record<MessageKey, string> = translations[useLocale.getState().locale]
  return catalog[key].replace(/\{(\w+)\}/g, (match, name: string) =>
    Object.hasOwn(values, name) ? String(values[name]) : match,
  )
}
