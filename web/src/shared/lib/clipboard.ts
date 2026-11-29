/** Returns false when the caller should offer a selectable copy dialog. */
export async function copyText(text: string): Promise<boolean> {
  if (window.isSecureContext && navigator.clipboard) {
    try {
      await navigator.clipboard.writeText(text)
      return true
    } catch {
      // A browser can deny the Clipboard API even in a secure context.
    }
  }

  const previousFocus = document.activeElement
  const input = document.createElement('textarea')
  input.value = text
  input.readOnly = true
  input.tabIndex = -1
  // The textarea must be rendered to select its text. Use a shipped class for CSP.
  input.className = 'clipboard-buffer'
  document.body.append(input)
  try {
    input.select()
    return document.execCommand('copy')
  } catch {
    return false
  } finally {
    input.remove()
    if (previousFocus instanceof HTMLElement) previousFocus.focus({ preventScroll: true })
  }
}
