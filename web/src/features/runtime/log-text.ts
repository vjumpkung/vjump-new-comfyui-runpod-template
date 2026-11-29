// Keep SGR formatting and tabs. All other terminal controls are excluded.
// eslint-disable-next-line no-control-regex
const terminalControls = /\x1b\[[0-9;:]{0,63}m|[\x00-\x08\x0a-\x1f\x7f-\x9f]/g

export function logText(text: string, styled = false): string {
  return text.replace(terminalControls, (control) => (styled && control.length > 1 ? control : ''))
}
