/** PH2 browser capability for picking JSON. Call directly from a user gesture. */
export function pickJsonFile(onPick: (file: File) => void): void {
  const input = document.createElement('input')
  input.type = 'file'
  input.accept = '.json'
  input.hidden = true
  input.addEventListener('change', () => {
    const file = input.files?.item(0)
    input.remove()
    if (file) onPick(file)
  })
  input.addEventListener('cancel', () => input.remove())
  document.body.append(input)
  input.click()
}
