// FR-FE-DS-1 / FR-FE-DS-2: globals.css must carry every DESIGN.md colour key with the same
// value, and the typography roles as Tailwind theme tokens.
import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'

import { describe, expect, it } from 'vitest'
import { parse } from 'yaml'

// Resolved from this file, not the working directory: web/src/app -> repository root.
const designPath = resolve(import.meta.dirname, '../../../DESIGN.md')
const cssPath = resolve(import.meta.dirname, 'globals.css')

interface TypographyRole {
  fontSize: string
  fontWeight?: number
  lineHeight?: number
  letterSpacing?: string
}

interface Design {
  colors: Record<string, string>
  typography: Record<string, TypographyRole>
}

function readDesign(): Design {
  const text = readFileSync(designPath, 'utf8')
  const match = /^---\r?\n([\s\S]*?)\r?\n---/.exec(text)
  if (!match) throw new Error('DESIGN.md has no frontmatter')
  return parse(match[1]) as Design
}

/** Values are compared after whitespace normalization only. */
function normalize(value: string): string {
  return value.replace(/\s+/g, ' ').trim()
}

/** The `--name: value` declarations of every block whose selector is exactly `selector`. */
function declarations(css: string, selector: string): Map<string, string> {
  const result = new Map<string, string>()
  const withoutComments = css.replace(/\/\*[\s\S]*?\*\//g, '')
  for (const [, blockSelector, body] of withoutComments.matchAll(/([^{}]+)\{([^{}]*)\}/g)) {
    // At-rules without a body (@import, @custom-variant) end in ';' and precede the selector.
    if (normalize(blockSelector.split(';').pop() ?? '') !== selector) continue
    for (const [, name, value] of body.matchAll(/(--[\w-]+)\s*:\s*([^;]+);/g)) {
      result.set(name, normalize(value))
    }
  }
  return result
}

const design = readDesign()
const css = readFileSync(cssPath, 'utf8')
const lightKeys = Object.keys(design.colors).filter((key) => !key.endsWith('-dark'))
const darkKeys = Object.keys(design.colors).filter((key) => key.endsWith('-dark'))
const baseName = (darkKey: string) => darkKey.slice(0, -'-dark'.length)

describe('DESIGN.md colour tokens in globals.css', () => {
  it('reads the frontmatter', () => {
    expect(lightKeys.length).toBeGreaterThan(20)
    expect(darkKeys.length).toBeGreaterThan(10)
  })

  it('declares every unsuffixed key on :root with the same value', () => {
    const light = declarations(css, ':root')
    const problems = lightKeys.flatMap((key) => {
      const actual = light.get(`--${key}`)
      const expected = normalize(design.colors[key])
      return actual === expected ? [] : [`--${key}: expected "${expected}", found "${actual}"`]
    })
    expect(problems).toEqual([])
  })

  it('declares every -dark key as the same variable inside .dark', () => {
    const dark = declarations(css, '.dark')
    const problems = darkKeys.flatMap((key) => {
      const actual = dark.get(`--${baseName(key)}`)
      const expected = normalize(design.colors[key])
      return actual === expected
        ? []
        : [`.dark --${baseName(key)} (${key}): expected "${expected}", found "${actual}"`]
    })
    expect(problems).toEqual([])
  })

  it('keeps keys without a -dark sibling constant (no .dark override)', () => {
    const dark = declarations(css, '.dark')
    const expected = new Set(darkKeys.map((key) => `--${baseName(key)}`))
    expect([...dark.keys()].filter((name) => !expected.has(name))).toEqual([])
  })

  it('maps every unsuffixed key through @theme inline', () => {
    const theme = declarations(css, '@theme inline')
    const problems = lightKeys.flatMap((key) =>
      theme.get(`--color-${key}`) === `var(--${key})` ? [] : [`--color-${key}`],
    )
    expect(problems).toEqual([])
  })
})

describe('DESIGN.md typography tokens in globals.css', () => {
  it('declares every role as a Tailwind @theme token, used as written', () => {
    const theme = declarations(css, '@theme')
    const problems: string[] = []
    for (const [role, style] of Object.entries(design.typography)) {
      const expected: [string, string | undefined][] = [
        [`--text-${role}`, style.fontSize],
        [`--text-${role}--line-height`, style.lineHeight?.toString()],
        [`--text-${role}--letter-spacing`, style.letterSpacing],
        [`--text-${role}--font-weight`, style.fontWeight?.toString()],
      ]
      for (const [name, value] of expected) {
        if (value === undefined) continue
        if (theme.get(name) !== normalize(value)) {
          problems.push(`${name}: expected "${value}", found "${theme.get(name)}"`)
        }
      }
    }
    expect(problems).toEqual([])
  })
})
