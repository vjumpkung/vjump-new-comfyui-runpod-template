// Runs after `vite build` (FR-FE-PLAT-4, FR-FE-PERF-1). Node built-ins only.
//   1. Writes `.br` (quality 11) and `.gz` (level 9) next to every text asset in dist/.
//   2. Prints a size report and enforces the budget: total = sum of brotli(text) plus raw
//      size of everything else (.woff2 and images), at most 1 MiB, with JS brotli at most
//      350 KiB.
//   3. Fails when an emitted stylesheet inlines a font as a `data:` URI, or when any `.woff`
//      (non-woff2) file is emitted (FR-FE-PLAT-6).
import { brotliCompressSync, constants, gzipSync } from 'node:zlib'
import { readdirSync, readFileSync, rmSync, statSync, writeFileSync } from 'node:fs'
import { extname, join, relative } from 'node:path'
import { fileURLToPath } from 'node:url'

const DIST = fileURLToPath(new URL('../dist/', import.meta.url))
const KIB = 1024
const TOTAL_BUDGET = 1024 * KIB
const JS_BUDGET = 350 * KIB
const TEXT_EXTENSIONS = new Set(['.html', '.js', '.css', '.svg', '.json', '.txt'])

function walk(dir) {
  return readdirSync(dir, { withFileTypes: true }).flatMap((entry) => {
    const path = join(dir, entry.name)
    return entry.isDirectory() ? walk(path) : [path]
  })
}

const name = (path) => relative(DIST, path).replaceAll('\\', '/')
const kib = (bytes) => (bytes / KIB).toFixed(1)

let files
try {
  files = walk(DIST)
} catch {
  console.error(`postbuild: ${DIST} does not exist; run \`vite build\` first.`)
  process.exit(1)
}

// Drop precompressed siblings from an earlier run so they are never counted or re-compressed.
for (const path of files) {
  if (path.endsWith('.br') || path.endsWith('.gz')) rmSync(path)
}
files = files.filter((path) => !path.endsWith('.br') && !path.endsWith('.gz'))

const rows = []
const errors = []

for (const path of files) {
  const extension = extname(path).toLowerCase()
  const raw = statSync(path).size

  if (extension === '.woff') errors.push(`${name(path)}: .woff is not allowed, ship woff2 only`)

  if (TEXT_EXTENSIONS.has(extension)) {
    const bytes = readFileSync(path)
    const brotli = brotliCompressSync(bytes, {
      params: {
        [constants.BROTLI_PARAM_QUALITY]: 11,
        [constants.BROTLI_PARAM_SIZE_HINT]: bytes.length,
      },
    })
    writeFileSync(`${path}.br`, brotli)
    writeFileSync(`${path}.gz`, gzipSync(bytes, { level: 9 }))
    rows.push({ file: name(path), kind: extension.slice(1), raw, counted: brotli.length })

    if (
      extension === '.css' &&
      /url\(\s*["']?data:[^,)]*(?:font|woff|ttf|otf|octet-stream)/i.test(bytes.toString('utf8'))
    ) {
      errors.push(`${name(path)}: a font is inlined as a data: URI (assetsInlineLimit must stay 0)`)
    }
  } else {
    rows.push({ file: name(path), kind: extension.slice(1) || 'file', raw, counted: raw })
  }
}

rows.sort((a, b) => b.counted - a.counted)
const total = rows.reduce((sum, row) => sum + row.counted, 0)
const jsBrotli = rows.filter((row) => row.kind === 'js').reduce((sum, row) => sum + row.counted, 0)

const width = Math.max(...rows.map((row) => row.file.length), 5) + 2
const line = (file, kind, raw, counted) =>
  `${file.padEnd(width)}${kind.padEnd(7)}${raw.padStart(10)}${counted.padStart(16)}`

console.log('\nBuild size report (text files counted as brotli, everything else raw)')
console.log(line('file', 'kind', 'raw KiB', 'counted KiB'))
for (const row of rows) console.log(line(row.file, row.kind, kib(row.raw), kib(row.counted)))
console.log('-'.repeat(width + 33))
console.log(line(`JS brotli (budget ${JS_BUDGET / KIB} KiB)`, '', '', kib(jsBrotli)))
console.log(line(`total (budget ${TOTAL_BUDGET / KIB} KiB)`, '', '', kib(total)))

if (total > TOTAL_BUDGET)
  errors.push(`total ${kib(total)} KiB exceeds the ${TOTAL_BUDGET / KIB} KiB budget`)
if (jsBrotli > JS_BUDGET)
  errors.push(`JS brotli ${kib(jsBrotli)} KiB exceeds the ${JS_BUDGET / KIB} KiB budget`)

if (errors.length > 0) {
  console.error('\npostbuild failed:')
  for (const error of errors) console.error(`  - ${error}`)
  process.exit(1)
}
console.log('\npostbuild: budgets met.')
