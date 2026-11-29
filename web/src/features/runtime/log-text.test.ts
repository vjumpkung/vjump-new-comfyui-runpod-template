import { expect, it } from 'vitest'

import { logText } from './log-text'

it('keeps colors for display and removes them for search', () => {
  const text = 'er\x1b[38:2::255:0:0mror\x1b[m\t✓'
  expect(logText(text)).toBe('error\t✓')
  expect(logText(text, true)).toBe(text)
})

it('rejects controls that change terminal state independently of styling', () => {
  const text = 'a\x1b[2J\x1b]0;title\x07\x9b2J\b\r\nb'
  expect(logText(text, true)).toBe('a[2J]0;title2Jb')
})
