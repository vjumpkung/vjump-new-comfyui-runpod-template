import { ThemeToggle } from './theme-toggle'

/** Sticky, translucent page header (DESIGN.md, Navigation). Navigation links arrive in PH2. */
export function Header() {
  return (
    <header className="sticky top-0 z-40 flex h-16 items-center border-b border-border bg-background/80 backdrop-blur-[12px]">
      <div className="mx-auto flex w-full max-w-5xl items-center justify-between px-6 sm:px-8">
        <span className="text-row-title text-foreground">Resource Manager</span>
        <ThemeToggle />
      </div>
    </header>
  )
}
