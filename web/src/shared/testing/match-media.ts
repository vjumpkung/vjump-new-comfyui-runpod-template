import { vi } from 'vitest'

type Listener = (event: MediaQueryListEvent) => void

/** A controllable stand-in for `window.matchMedia` (jsdom does not implement it). */
export interface FakeMatchMedia {
  /** Sets whether `query` matches and notifies its `change` listeners. */
  set: (query: string, matches: boolean) => void
}

/** Installs the fake as `window.matchMedia`; `initial` maps queries to their starting value. */
export function installMatchMedia(initial: Record<string, boolean> = {}): FakeMatchMedia {
  const state = new Map(Object.entries(initial))
  const listeners = new Map<string, Set<Listener>>()

  function listenersFor(query: string): Set<Listener> {
    let set = listeners.get(query)
    if (!set) {
      set = new Set()
      listeners.set(query, set)
    }
    return set
  }

  vi.stubGlobal(
    'matchMedia',
    (query: string) =>
      ({
        media: query,
        get matches() {
          return state.get(query) ?? false
        },
        addEventListener: (_type: string, listener: Listener) => listenersFor(query).add(listener),
        removeEventListener: (_type: string, listener: Listener) =>
          listenersFor(query).delete(listener),
      }) as unknown as MediaQueryList,
  )

  return {
    set: (query, matches) => {
      state.set(query, matches)
      for (const listener of listenersFor(query)) {
        listener({ matches, media: query } as MediaQueryListEvent)
      }
    },
  }
}
