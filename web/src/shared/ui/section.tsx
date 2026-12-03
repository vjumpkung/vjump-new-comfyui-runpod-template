import type { ReactNode } from 'react'

import { Card, CardContent, CardHeader } from './card'

export function Section({
  id,
  title,
  children,
}: {
  id?: string
  title: string
  children: ReactNode
}) {
  return (
    <Card id={id} className="min-w-0 scroll-mt-24">
      <CardHeader>
        <h2 className="text-section-title">
          <span className="marker marker-cyan">{title}</span>
        </h2>
      </CardHeader>
      <CardContent>{children}</CardContent>
    </Card>
  )
}
