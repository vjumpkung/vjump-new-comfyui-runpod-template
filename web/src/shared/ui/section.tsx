import type { ReactNode } from 'react'

import { Card, CardContent, CardHeader } from './card'

export function Section({ title, children }: { title: string; children: ReactNode }) {
  return (
    <Card className="min-w-0">
      <CardHeader>
        <h2 className="text-section-title">
          <span className="marker marker-cyan">{title}</span>
        </h2>
      </CardHeader>
      <CardContent>{children}</CardContent>
    </Card>
  )
}
