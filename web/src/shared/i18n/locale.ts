import { create } from 'zustand'

export type Locale = 'en' | 'th'
const storageKey = 'resource-manager.locale'

function readLocale(): Locale {
  try {
    return localStorage.getItem(storageKey) === 'th' ? 'th' : 'en'
  } catch {
    return 'en'
  }
}

interface LocaleState {
  locale: Locale
  setLocale: (locale: Locale) => void
}

function applyLocale(locale: Locale) {
  document.documentElement.lang = locale
}

export const useLocale = create<LocaleState>()((set) => ({
  locale: 'en',
  setLocale: (locale) => {
    applyLocale(locale)
    set({ locale })
    try {
      localStorage.setItem(storageKey, locale)
    } catch {
      // The current tab retains the choice when storage is unavailable.
    }
  },
}))

export function initLocale() {
  const locale = readLocale()
  applyLocale(locale)
  useLocale.setState({ locale })
}
