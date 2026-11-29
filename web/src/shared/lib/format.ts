const decimal = new Intl.NumberFormat('en', { maximumFractionDigits: 1 })
const dateTime = new Intl.DateTimeFormat('en', { dateStyle: 'medium', timeStyle: 'short' })
const units = ['B', 'KiB', 'MiB', 'GiB', 'TiB', 'PiB']

export function formatBytes(bytes: number): string {
  let amount = Math.max(0, bytes)
  let unit = 0
  while (amount >= 1024 && unit < units.length - 1) {
    amount /= 1024
    unit += 1
  }
  return `${decimal.format(amount)} ${units[unit]}`
}

export function formatNumber(value: number): string {
  return decimal.format(value)
}

export function formatDateTime(epochMs: number): string {
  return dateTime.format(epochMs)
}
