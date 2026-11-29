import { cn } from 'cn'
import { ExternalLink } from 'lucide-react'

import { RuntimeControls, type RuntimeControlsProps } from '@/features/runtime/runtime-controls'
import { t } from '@/shared/i18n/t'
import { pages, type Page } from '@/shared/lib/hash-page'
import { buttonVariants } from '@/shared/ui/button'

import { ThemeToggle } from './theme-toggle'

export const pageLabel = {
  overview: 'nav.overview',
  comfyui: 'nav.comfyui',
  models: 'nav.models',
  nodes: 'nav.customNodes',
  outputs: 'nav.outputs',
  settings: 'nav.settings',
} as const

interface NavigationProps {
  page: Page
}

function Navigation({ page, mobile = false }: NavigationProps & { mobile?: boolean }) {
  return (
    <nav
      aria-label={t('app.navigation')}
      className={mobile ? 'min-w-0 overflow-x-auto lg:hidden' : 'hidden lg:block'}
    >
      <ul
        className={
          mobile
            ? 'flex min-w-max items-center justify-between gap-1 px-5 pt-1 pb-2 sm:px-8'
            : 'flex items-center gap-1'
        }
      >
        {pages.map((item) => (
          <li key={item} className={mobile ? 'grow' : undefined}>
            <a
              href={`#/${item}`}
              aria-current={page === item ? 'page' : undefined}
              className={
                mobile
                  ? 'flex min-h-10 w-full items-center justify-center rounded-full px-3 text-control whitespace-nowrap text-muted-foreground transition-colors hover:bg-muted aria-[current=page]:bg-primary aria-[current=page]:font-semibold aria-[current=page]:text-ink'
                  : 'inline-flex min-h-10 items-center rounded-md px-1.5 text-control whitespace-nowrap text-muted-foreground transition-colors hover:text-foreground aria-[current=page]:font-semibold aria-[current=page]:text-foreground lg:px-2.5'
              }
            >
              <span className={!mobile && page === item ? 'marker marker-yellow' : undefined}>
                {t(pageLabel[item])}
              </span>
            </a>
          </li>
        ))}
      </ul>
    </nav>
  )
}

export function Header({
  page,
  runtime,
  comfyHref,
}: NavigationProps & { runtime: RuntimeControlsProps; comfyHref?: string }) {
  return (
    <header className="sticky top-0 z-40 border-b bg-background/80 backdrop-blur-[12px]">
      <div className="mx-auto flex h-16 w-full max-w-5xl items-center justify-between gap-2 px-6 max-[24rem]:gap-1 max-[24rem]:px-4 sm:px-8 lg:gap-4">
        <span className="min-w-0 text-row-title wrap-anywhere text-foreground max-[24rem]:text-control">
          {t('app.name')}
        </span>
        <div className="flex shrink-0 items-center gap-2 max-[24rem]:gap-1 lg:gap-4">
          <Navigation page={page} />
          <div className="hidden h-6 border-l lg:block" aria-hidden="true" />
          <RuntimeControls {...runtime} compact />
          <a
            className={cn(
              buttonVariants({
                variant: 'outline',
                size: 'icon',
                className: 'aria-disabled:opacity-50 aria-disabled:hover:bg-card',
              }),
            )}
            href={comfyHref}
            role={comfyHref ? undefined : 'link'}
            aria-disabled={comfyHref ? undefined : true}
            aria-label={t('services.comfyui')}
            title={t(comfyHref ? 'services.comfyui' : 'services.comfyUnavailable')}
            target="_blank"
            rel="noopener"
          >
            <ExternalLink aria-hidden="true" />
          </a>
          <ThemeToggle />
        </div>
      </div>
      <Navigation page={page} mobile />
    </header>
  )
}
