import { matchesMedia, REDUCED_MOTION_QUERY } from '@/shared/lib/media'

export const QUEUE_SECTION_ID = 'download-queue'

/** Scrolls the Models page to its download queue, instantly when reduced motion is preferred. */
export function revealQueue(): void {
  document.getElementById(QUEUE_SECTION_ID)?.scrollIntoView?.({
    behavior: matchesMedia(REDUCED_MOTION_QUERY) ? 'instant' : 'smooth',
    block: 'start',
  })
}
