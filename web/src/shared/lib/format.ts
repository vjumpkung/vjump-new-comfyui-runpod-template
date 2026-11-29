const formats = Object.fromEntries(
  ['en', 'th'].map((locale) => [
    locale,
    {
      decimal: new Intl.NumberFormat(locale, { maximumFractionDigits: 1 }),
      dateTime: new Intl.DateTimeFormat(locale, { dateStyle: 'medium', timeStyle: 'short' }),
    },
  ]),
)
const units = ['B', 'KiB', 'MiB', 'GiB', 'TiB', 'PiB']

function currentFormat() {
  return formats[document.documentElement.lang] ?? formats.en
}

export function formatBytes(bytes: number): string {
  let amount = Math.max(0, bytes)
  let unit = 0
  while (amount >= 1024 && unit < units.length - 1) {
    amount /= 1024
    unit += 1
  }
  return `${formatNumber(amount)} ${units[unit]}`
}

export function formatNumber(value: number): string {
  return currentFormat().decimal.format(value)
}

export function formatDateTime(epochMs: number): string {
  return currentFormat().dateTime.format(epochMs)
}
