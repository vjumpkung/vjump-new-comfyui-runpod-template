/** Most repositories one install job may hold (FR-BE-NODE-2). */
export const MAX_NODE_URLS = 100

export type NodeUrlError =
  | 'whitespace'
  | 'scheme'
  | 'host'
  | 'credentials'
  | 'query'
  | 'path'
  | 'name'
  | 'duplicate'
  | 'limit'

export interface NodeUrlEntry {
  url: string
  error?: NodeUrlError
}

/** One trimmed URL per line; blank lines are dropped. */
export function splitNodeLines(text: string): string[] {
  return text
    .split(/\r\n|\r|\n/)
    .map((line) => line.trim())
    .filter((line) => line.length > 0)
}

// The rules mirror the server's `RepoUrl::parse`, except that plain http is rejected here.
function urlError(url: string): NodeUrlError | undefined {
  // eslint-disable-next-line no-control-regex
  if (/[\s\u0000-\u001f\u007f]/.test(url)) return 'whitespace'
  if (!/^https:\/\//i.test(url)) return 'scheme'
  const rest = url.slice('https://'.length)
  const slash = rest.indexOf('/')
  const authority = slash === -1 ? rest : rest.slice(0, slash)
  if (authority === '') return 'host'
  if (authority.includes('@')) return 'credentials'
  if (/[?#]/.test(url)) return 'query'
  const segments = (slash === -1 ? '' : rest.slice(slash)).split('/').filter(Boolean)
  if (segments.length < 2) return 'path'
  const name = segments[segments.length - 1].replace(/\.git$/i, '')
  if (!/^[A-Za-z0-9._-]+$/.test(name) || name === '.' || name === '..') return 'name'
}

/**
 * Checks each URL in list order. A repeat of an earlier URL is a duplicate, and valid URLs past
 * the job limit are refused.
 */
export function validateNodeUrls(urls: string[]): NodeUrlEntry[] {
  const seen = new Set<string>()
  let valid = 0
  return urls.map((url) => {
    let error = urlError(url)
    if (!error && seen.has(url)) error = 'duplicate'
    seen.add(url)
    if (!error && valid >= MAX_NODE_URLS) error = 'limit'
    if (!error) valid += 1
    return error ? { url, error } : { url }
  })
}
