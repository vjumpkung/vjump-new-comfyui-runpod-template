import { useEffect } from 'react'

import { applyTheme, useResolvedTheme } from '@/shared/lib/theme'

import { Header } from './shell/header'

/** Tells `public/boot.js` and the index.html loading state that the app is running. */
function signalMounted() {
  document.documentElement.dataset.appMounted = 'true'
  window.dispatchEvent(new Event('app:mounted'))
}

/** The app shell: header and the (still empty) page body. */
export function App() {
  const theme = useResolvedTheme()

  useEffect(() => {
    applyTheme(theme)
  }, [theme])

  useEffect(signalMounted, [])

  return (
    <>
      <Header />
      <main className="mx-auto w-full max-w-5xl px-5 py-10 sm:px-8 sm:py-14" />
    </>
  )
}
