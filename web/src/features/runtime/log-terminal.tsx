import { FitAddon } from '@xterm/addon-fit'
import { Terminal, type IBuffer } from '@xterm/xterm'
import { useEffect, useRef } from 'react'
import '@xterm/xterm/css/xterm.css'

import { MAX_LOG_LINES } from './log-buffer'
import { logText } from './log-text'

interface Row {
  seq: number
  text: string
}

function lineStart(buffer: IBuffer, row: number): number {
  while (row > 0 && buffer.getLine(row)?.isWrapped) row--
  return row
}

function terminalTheme(node: HTMLElement) {
  const style = getComputedStyle(node)
  return {
    background: style.getPropertyValue('--code-bg').trim(),
    foreground: style.getPropertyValue('--code-fg').trim(),
    selectionInactiveBackground: style.getPropertyValue('--primary').trim(),
  }
}

function writeRows(rows: readonly Row[]): string {
  // Isolate each logical line so filtering and replay cannot inherit its colors.
  return rows.map(({ text }) => logText(text, true) + '\x1b[0m').join('\r\n')
}

function openTerminal(node: HTMLDivElement, label: string, pause: () => void) {
  const family = getComputedStyle(node).fontFamily
  const terminal = new Terminal({
    disableStdin: true,
    scrollback: MAX_LOG_LINES,
    fontFamily: family,
    fontSize: 13,
    lineHeight: 1.32,
    cursorInactiveStyle: 'none',
    theme: terminalTheme(node),
  })
  const fit = new FitAddon()
  terminal.loadAddon(fit)
  let disposed = false
  let opened = false
  let following = true
  let fitting = false
  let written: readonly Row[] = []
  let queue = (
    document.fonts?.load(`13px ${family}`).catch(() => undefined) ?? Promise.resolve()
  ).then(() => {
    if (disposed) return
    terminal.open(node)
    opened = true
    terminal.textarea?.setAttribute('aria-label', label)
    resize()
  })

  function enqueue(operation: () => void | Promise<void>) {
    queue = queue.then(() => {
      if (!disposed) return operation()
    })
  }

  function resize() {
    if (!opened) return
    fitting = true
    fit.fit()
    fitting = false
    if (following) terminal.scrollToBottom()
  }

  const observer = new ResizeObserver(resize)
  observer.observe(node)
  const theme = new MutationObserver(() => {
    terminal.options.theme = terminalTheme(node)
  })
  theme.observe(document.documentElement, { attributeFilter: ['class'] })

  terminal.attachCustomKeyEventHandler((event) => {
    if (event.type === 'keydown' && !event.altKey && !event.ctrlKey && !event.metaKey) {
      const scroll: Record<string, () => void> = {
        ArrowUp: () => terminal.scrollLines(-1),
        ArrowDown: () => terminal.scrollLines(1),
        PageUp: () => terminal.scrollPages(-1),
        PageDown: () => terminal.scrollPages(1),
        Home: () => terminal.scrollToTop(),
        End: () => terminal.scrollToBottom(),
      }
      if (Object.hasOwn(scroll, event.key)) {
        event.preventDefault()
        scroll[event.key]()
      }
    }
    // Let the browser handle Tab and copy, which xterm otherwise intercepts.
    return false
  })
  terminal.onScroll((top) => {
    if (following && !fitting && top < terminal.buffer.active.baseY) {
      following = false
      pause()
    }
  })

  return {
    update(rows: readonly Row[]) {
      enqueue(() => {
        const previous = written
        written = rows
        const last = previous.at(-1)
        const retained = last ? rows.findLastIndex((row) => row === last) : -1
        if (retained >= 0 && retained === rows.length - 1) return

        const buffer = terminal.buffer.active
        if (!following && buffer.baseY > 0 && buffer.viewportY === buffer.baseY) {
          terminal.scrollLines(-1)
        }
        const predecessor = previous.at(-2)
        const replaceAt = predecessor ? rows.findLastIndex((row) => row === predecessor) + 1 : 0
        const cursor = buffer.baseY + buffer.cursorY
        const up = cursor - lineStart(buffer, cursor)
        let data: string
        if (retained >= 0) {
          data = '\r\n' + writeRows(rows.slice(retained + 1))
        } else if (replaceAt > 0 && replaceAt < rows.length && up <= buffer.cursorY) {
          data = '\r' + (up ? `\x1b[${up}A` : '') + '\x1b[J' + writeRows(rows.slice(replaceAt))
        } else {
          terminal.reset()
          data = '\x1b[?25l' + writeRows(rows)
        }
        return new Promise<void>((resolve) => {
          terminal.write(data, () => {
            if (!disposed && following) terminal.scrollToBottom()
            resolve()
          })
        })
      })
    },
    follow(value: boolean) {
      following = value
      if (value) enqueue(() => terminal.scrollToBottom())
    },
    select(selection?: { seq: number }) {
      enqueue(() => {
        terminal.clearSelection()
        if (!selection) return
        const index = written.findIndex(({ seq }) => seq === selection.seq)
        if (index < 0) return
        const buffer = terminal.buffer.active
        let end = buffer.baseY + buffer.cursorY
        let start = lineStart(buffer, end)
        for (let i = written.length - 1; i > index; i--) {
          end = start - 1
          if (end < 0) return
          start = lineStart(buffer, end)
        }
        terminal.scrollToLine(Math.max(0, start - Math.floor(terminal.rows / 2)))
        terminal.selectLines(start, end)
      })
    },
    dispose() {
      disposed = true
      observer.disconnect()
      theme.disconnect()
      terminal.dispose()
    },
  }
}

export function LogTerminal({
  rows,
  label,
  follow,
  selection,
  pause,
}: {
  rows: readonly Row[]
  label: string
  follow: boolean
  selection?: { seq: number }
  pause: () => void
}) {
  const host = useRef<HTMLDivElement>(null)
  const session = useRef<ReturnType<typeof openTerminal>>(null)
  useEffect(() => {
    const terminal = openTerminal(host.current!, label, pause)
    session.current = terminal
    return () => {
      session.current = null
      terminal.dispose()
    }
  }, [label, pause])
  useEffect(() => session.current?.follow(follow), [follow, label, pause])
  useEffect(() => session.current?.update(rows), [rows, label, pause])
  useEffect(() => session.current?.select(selection), [selection, label, pause])

  return (
    <div
      role="region"
      aria-label={label}
      className="h-[min(50vh,32rem)] min-h-48 overflow-hidden rounded-xl bg-code-bg px-3 py-2 font-mono has-[:focus-visible]:outline-2 has-[:focus-visible]:outline-offset-2 has-[:focus-visible]:outline-ring"
    >
      <div ref={host} className="h-full w-full" />
    </div>
  )
}
