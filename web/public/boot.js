/*
 * Boot shell (FR-FE-BOOT-2). Plain ES2017 script: no modules, no imports, not part of the
 * app bundle. It runs before the app and
 *   1. sets the first-paint theme from the saved or system preference (class `dark` on <html>),
 *   2. shows a failure panel when the bundle fails to download or parse, or when the app
 *      has not mounted after 10 seconds, and
 *   3. probes /api/v1/health on a failure to tell "server unreachable" from an app fault.
 * The app signals a successful start with the `app:mounted` event (and data-app-mounted
 * on <html>). From then on no listener or timer from this file is left running.
 */
;(function () {
  'use strict'

  var MOUNT_TIMEOUT_MS = 10000
  var PROBE_TIMEOUT_MS = 5000
  var COMFY_PORT = 8188
  var JUPYTER_PORT = 8888

  var root = document.documentElement
  var mountTimer = 0
  var failed = false

  var theme
  try {
    theme = window.localStorage.getItem('resource-manager.theme')
  } catch (error) {
    // Storage is optional.
  }
  try {
    if (
      theme === 'dark' ||
      (theme !== 'light' && window.matchMedia('(prefers-color-scheme: dark)').matches)
    ) {
      root.classList.add('dark')
    }
  } catch (error) {
    // No matchMedia: keep the light default.
  }

  var PANELS = {
    unreachable: {
      title: 'Server unreachable',
      text: 'The Resource Manager did not answer. It may be stopped or still starting. These services may still be available:',
    },
    bundle: {
      title: 'The app failed to load',
      text: 'A file of the app could not be downloaded or read. Reload the page, or use one of these links:',
    },
    timeout: {
      title: 'The app did not start',
      text: 'The app loaded but did not start within 10 seconds. Reload the page, or use one of these links:',
    },
  }

  function isMounted() {
    return root.getAttribute('data-app-mounted') === 'true'
  }

  /** The current page URL with its port replaced (FR-BE-SYS-4, rule 4). */
  function serviceUrl(port) {
    var url = new URL(window.location.href)
    url.username = ''
    url.password = ''
    url.port = String(port)
    url.pathname = '/'
    url.search = ''
    url.hash = ''
    return url.toString()
  }

  function element(tag, className, text) {
    var node = document.createElement(tag)
    if (className) node.className = className
    if (text) node.textContent = text
    return node
  }

  function showPanel(kind) {
    var spec = PANELS[kind]
    var panel = element('section', 'rm-panel')
    panel.setAttribute('role', 'alert')
    panel.setAttribute('data-boot-panel', kind)
    panel.appendChild(element('h1', 'rm-panel__title', spec.title))
    panel.appendChild(element('p', 'rm-panel__text', spec.text))

    var links = element('div', 'rm-panel__links')
    var targets = [
      ['ComfyUI', serviceUrl(COMFY_PORT)],
      ['JupyterLab', serviceUrl(JUPYTER_PORT)],
      ['Safe page', '/safe'],
    ]
    targets.forEach(function (target) {
      var link = element('a', 'rm-panel__link', target[0])
      link.setAttribute('href', target[1])
      links.appendChild(link)
    })
    panel.appendChild(links)

    var host = document.getElementById('root') || document.body
    var wrapper = element('div', 'rm-boot')
    wrapper.appendChild(panel)
    host.textContent = ''
    host.appendChild(wrapper)
  }

  /** Calls done(true) when /api/v1/health answers 2xx, otherwise done(false). */
  function probeHealth(done) {
    var settled = false
    var timer = 0
    function finish(reachable) {
      if (settled) return
      settled = true
      window.clearTimeout(timer)
      done(reachable)
    }
    timer = window.setTimeout(function () {
      finish(false)
    }, PROBE_TIMEOUT_MS)
    try {
      window.fetch('/api/v1/health', { cache: 'no-store', credentials: 'same-origin' }).then(
        function (response) {
          finish(response.ok)
        },
        function () {
          finish(false)
        },
      )
    } catch (error) {
      finish(false)
    }
  }

  function whenDomReady(callback) {
    if (document.readyState === 'loading') {
      document.addEventListener('DOMContentLoaded', callback, { once: true })
    } else {
      callback()
    }
  }

  /** reason is 'bundle' (script error) or 'timeout' (not mounted in time). */
  function fail(reason) {
    if (failed || isMounted()) return
    failed = true
    window.clearTimeout(mountTimer)
    probeHealth(function (reachable) {
      whenDomReady(function () {
        if (isMounted()) return
        showPanel(reachable ? reason : 'unreachable')
      })
    })
  }

  function onError(event) {
    if (failed || isMounted()) return
    var target = event.target
    // Script load failures do not bubble; the capture listener on window sees them.
    if (target && target !== window && target.tagName === 'SCRIPT') {
      fail('bundle')
    } else if (event.error instanceof SyntaxError) {
      fail('bundle')
    }
  }

  function onMounted() {
    window.clearTimeout(mountTimer)
    window.removeEventListener('error', onError, true)
    window.removeEventListener('app:mounted', onMounted)
  }

  window.addEventListener('error', onError, true)
  window.addEventListener('app:mounted', onMounted)
  mountTimer = window.setTimeout(function () {
    fail('timeout')
  }, MOUNT_TIMEOUT_MS)
})()
