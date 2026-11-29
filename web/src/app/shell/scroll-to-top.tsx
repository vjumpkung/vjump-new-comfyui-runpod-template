import { ArrowUp } from 'lucide-react'
import { useSyncExternalStore, type RefObject } from 'react'

import { t } from '@/shared/i18n/t'
import { matchesMedia, REDUCED_MOTION_QUERY } from '@/shared/lib/media'
import { Button } from '@/shared/ui/button'

function subscribeScroll(onChange: () => void) {
  window.addEventListener('scroll', onChange, { passive: true })
  return () => window.removeEventListener('scroll', onChange)
}

function pastScrollThreshold() {
  return window.scrollY > 400
}

export function ScrollToTop({ headingRef }: { headingRef: RefObject<HTMLHeadingElement | null> }) {
  const visible = useSyncExternalStore(subscribeScroll, pastScrollThreshold)

  return (
    <Button
      type="button"
      size="icon-lg"
      aria-label={t('app.scrollToTop')}
      inert={!visible}
      className={`fixed right-5 bottom-5 z-40 shadow-lg transition-[opacity,translate,background-color] duration-200 motion-safe:hover:-translate-y-0.5 sm:right-8 sm:bottom-8 ${visible ? 'opacity-100' : 'pointer-events-none opacity-0'}`}
      onClick={() => {
        headingRef.current?.focus({ preventScroll: true })
        window.scrollTo({
          top: 0,
          behavior: matchesMedia(REDUCED_MOTION_QUERY) ? 'instant' : 'smooth',
        })
      }}
    >
      <ArrowUp aria-hidden="true" />
    </Button>
  )
}
