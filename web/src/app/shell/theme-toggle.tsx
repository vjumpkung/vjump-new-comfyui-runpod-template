import { Moon, Sun } from 'lucide-react'

import { useResolvedTheme, useThemeStore } from '@/shared/lib/theme'
import { Button } from '@/shared/ui/button'

/** Outlined 40 px circle that flips between the light and dark theme (DESIGN.md, Buttons). */
export function ThemeToggle() {
  const theme = useResolvedTheme()
  const toggle = useThemeStore((state) => state.toggle)
  const dark = theme === 'dark'

  return (
    <Button
      variant="outline"
      size="icon"
      className="hover:border-accent hover:bg-card"
      aria-label={dark ? 'Switch to light theme' : 'Switch to dark theme'}
      onClick={toggle}
    >
      {dark ? (
        <Sun className="size-[18px]" aria-hidden="true" />
      ) : (
        <Moon className="size-[18px]" aria-hidden="true" />
      )}
    </Button>
  )
}
