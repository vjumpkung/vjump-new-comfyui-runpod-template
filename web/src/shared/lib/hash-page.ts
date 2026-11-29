import { useSyncExternalStore } from 'react'

export const pages = ['overview', 'comfyui', 'models', 'nodes', 'outputs', 'settings'] as const
export type Page = (typeof pages)[number]

function subscribe(notify: () => void) {
  window.addEventListener('hashchange', notify)
  return () => window.removeEventListener('hashchange', notify)
}

function currentPage(): Page {
  const hash = window.location.hash
  return pages.find((page) => hash === `#/${page}`) ?? 'overview'
}

export function useHashPage(): Page {
  return useSyncExternalStore(subscribe, currentPage)
}
