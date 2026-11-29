import { Input as InputPrimitive } from '@base-ui/react/input'
import { cn } from 'cn'

const inputClass =
  'h-11 w-full min-w-0 rounded-lg border border-input bg-card px-3 text-base text-foreground placeholder:text-muted-foreground focus:border-ring disabled:opacity-50 aria-invalid:border-destructive sm:text-control'

function Input({ className, ...props }: InputPrimitive.Props) {
  return <InputPrimitive data-slot="input" className={cn(inputClass, className)} {...props} />
}

export { Input, inputClass }
