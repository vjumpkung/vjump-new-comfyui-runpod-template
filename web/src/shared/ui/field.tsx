import { Field as FieldPrimitive } from '@base-ui/react/field'
import { cn } from 'cn'
import type { ComponentProps } from 'react'

export function FieldGroup({ className, ...props }: ComponentProps<'div'>) {
  return <div data-slot="field-group" className={cn('grid gap-4', className)} {...props} />
}

export function Field({ className, ...props }: FieldPrimitive.Root.Props) {
  return (
    <FieldPrimitive.Root data-slot="field" className={cn('grid gap-2', className)} {...props} />
  )
}

export function FieldLabel({ className, ...props }: FieldPrimitive.Label.Props) {
  return (
    <FieldPrimitive.Label
      data-slot="field-label"
      className={cn('text-control', className)}
      {...props}
    />
  )
}
