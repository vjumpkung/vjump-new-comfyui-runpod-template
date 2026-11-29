import { Moon, Sun } from 'lucide-react'

import { t } from '@/shared/i18n/t'
import { useResolvedTheme, useThemeStore } from '@/shared/lib/theme'
import { Button } from '@/shared/ui/button'

export function ThemeToggle() {
  const theme = useResolvedTheme()
  const toggle = useThemeStore((state) => state.toggle)
  const dark = theme === 'dark'

  return (
    <Button
      variant="outline"
      size="icon"
      className="hover:border-accent hover:bg-card"
      aria-label={t(dark ? 'shell.switchToLight' : 'shell.switchToDark')}
      onClick={toggle}
    >
      {dark ? <Sun aria-hidden="true" /> : <Moon aria-hidden="true" />}
    </Button>
  )
}
