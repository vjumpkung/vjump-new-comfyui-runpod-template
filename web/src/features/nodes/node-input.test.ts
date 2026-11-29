import { describe, expect, it } from 'vitest'

import { MAX_NODE_URLS, splitNodeLines, validateNodeUrls, type NodeUrlError } from './node-input'

const errorOf = (url: string) => validateNodeUrls([url])[0].error

describe('custom node URL input', () => {
  it('splits pasted text into trimmed lines and drops blanks', () => {
    expect(splitNodeLines('  https://a.test/o/r \r\n\r\n\thttps://a.test/o/s\n  \rlast')).toEqual([
      'https://a.test/o/r',
      'https://a.test/o/s',
      'last',
    ])
    expect(splitNodeLines('  \n\n')).toEqual([])
  })

  it.each([
    'https://github.com/owner/repository',
    'https://github.com/owner/repository.git',
    'HTTPS://github.com/owner/Repo_Name-1.0/',
    'https://git.example.test/group/sub/repo',
  ])('accepts %s', (url) => expect(errorOf(url)).toBeUndefined())

  it.each<[string, NodeUrlError]>([
    ['http://github.com/owner/repository', 'scheme'],
    ['git@github.com:owner/repository.git', 'scheme'],
    ['github.com/owner/repository', 'scheme'],
    ['https:///owner/repository', 'host'],
    ['https://user:secret@github.com/owner/repository', 'credentials'],
    ['https://token@github.com/owner/repository', 'credentials'],
    ['https://github.com/owner/repository?ref=main', 'query'],
    ['https://github.com/owner/repository#readme', 'query'],
    ['https://github.com/owner', 'path'],
    ['https://github.com', 'path'],
    ['https://github.com/owner/', 'path'],
    ['https://github.com/owner/repo%20name', 'name'],
    ['https://github.com/owner/..', 'name'],
    ['https://github.com/owner/.git', 'name'],
    ['https://github.com/owner/repo sitory', 'whitespace'],
    ['https://github.com/owner/repo\u0007', 'whitespace'],
  ])('rejects %s as %s', (url, error) => expect(errorOf(url)).toBe(error))

  it('flags repeats of an earlier URL as duplicates', () => {
    const first = 'https://github.com/owner/one'
    expect(validateNodeUrls([first, 'https://github.com/owner/two', first, first])).toEqual([
      { url: first },
      { url: 'https://github.com/owner/two' },
      { url: first, error: 'duplicate' },
      { url: first, error: 'duplicate' },
    ])
    expect(validateNodeUrls(['bad', 'bad'])[1].error).toBe('scheme')
  })

  it('accepts exactly 100 valid URLs and refuses the ones after them', () => {
    const urls = Array.from({ length: MAX_NODE_URLS + 2 }, (_, i) => `https://h.test/o/r${i}`)
    const entries = validateNodeUrls(urls)
    expect(entries.filter(({ error }) => !error)).toHaveLength(MAX_NODE_URLS)
    expect(entries.slice(MAX_NODE_URLS).map(({ error }) => error)).toEqual(['limit', 'limit'])
    // Invalid rows do not use up the limit.
    const mixed = validateNodeUrls(['bad', ...urls.slice(0, MAX_NODE_URLS)])
    expect(mixed.filter(({ error }) => !error)).toHaveLength(MAX_NODE_URLS)
  })
})
