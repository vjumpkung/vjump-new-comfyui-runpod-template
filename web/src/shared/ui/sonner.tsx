import { Toaster as Sonner } from 'sonner'
import 'sonner/dist/styles.css'

export function Toaster({ label }: { label: string }) {
  return (
    <Sonner
      position="bottom-right"
      containerAriaLabel={label}
      toastOptions={{
        unstyled: true,
        classNames: {
          toast:
            'flex w-full items-center gap-3 rounded-xl border bg-popover p-4 text-popover-foreground shadow-lg',
          title: 'text-control',
        },
      }}
    />
  )
}
