import { RuntimeControls, type RuntimeControlsProps } from '@/features/runtime/runtime-controls'
import { t } from '@/shared/i18n/t'

import { ThemeToggle } from './theme-toggle'

const pages = ['overview', 'comfyui', 'models', 'nodes', 'outputs', 'settings'] as const
export type Page = (typeof pages)[number]

interface NavigationProps {
  page: Page
  onNavigate: (page: Page) => void
}

function Navigation({ page, onNavigate, mobile = false }: NavigationProps & { mobile?: boolean }) {
  return (
    <nav
      aria-label={t('app.navigation')}
      className={mobile ? 'min-w-0 overflow-x-auto md:hidden' : 'hidden md:block'}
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
            <button
              type="button"
              aria-current={page === item ? 'page' : undefined}
              onClick={() => onNavigate(item)}
              className={
                mobile
                  ? 'block min-h-10 w-full cursor-pointer rounded-full px-3 text-control whitespace-nowrap text-muted-foreground transition-colors hover:bg-muted aria-[current=page]:bg-primary aria-[current=page]:font-semibold aria-[current=page]:text-ink'
                  : 'min-h-10 cursor-pointer rounded-md px-1.5 text-control whitespace-nowrap text-muted-foreground transition-colors hover:text-foreground aria-[current=page]:font-semibold aria-[current=page]:text-foreground lg:px-2.5'
              }
            >
              <span className={!mobile && page === item ? 'marker marker-yellow' : undefined}>
                {t(`page.${item}`)}
              </span>
            </button>
          </li>
        ))}
      </ul>
    </nav>
  )
}

export function Header({
  page,
  onNavigate,
  runtime,
}: NavigationProps & { runtime: RuntimeControlsProps }) {
  return (
    <header className="sticky top-0 z-40 border-b bg-background/80 backdrop-blur-[12px]">
      <div className="mx-auto flex h-16 w-full max-w-5xl items-center justify-between gap-2 px-6 sm:px-8 lg:gap-4">
        <span className="text-row-title text-foreground">{t('app.name')}</span>
        <div className="flex shrink-0 items-center gap-2 lg:gap-4">
          <Navigation page={page} onNavigate={onNavigate} />
          <div className="hidden h-6 border-l md:block" aria-hidden="true" />
          <RuntimeControls {...runtime} compact />
          <ThemeToggle />
        </div>
      </div>
      <Navigation page={page} onNavigate={onNavigate} mobile />
    </header>
  )
}
