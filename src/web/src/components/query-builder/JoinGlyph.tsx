import { useId } from 'react'
import { cn } from '@/lib/utils'
import type { JoinType } from './sql-builder'

/**
 * How two tables meet, drawn as two overlapping circles — the table already
 * there on the left, the joined one on the right — with the rows kept filled in.
 */
export function JoinGlyph({ type, className }: { type: JoinType; className?: string }) {
  const clip = `qb-join-${useId().replace(/[^a-zA-Z0-9_-]/g, '')}`
  return (
    <svg viewBox="0 0 34 22" className={cn('h-4 w-[26px] shrink-0', className)} aria-hidden="true">
      <defs>
        <clipPath id={clip}>
          <circle cx="12" cy="11" r="9" />
        </clipPath>
      </defs>
      <g className="fill-current" opacity="0.32">
        {type === 'LEFT' || type === 'FULL' ? <circle cx="12" cy="11" r="9" /> : null}
        {type === 'RIGHT' || type === 'FULL' ? <circle cx="22" cy="11" r="9" /> : null}
        {type === 'INNER' ? <circle cx="22" cy="11" r="9" clipPath={`url(#${clip})`} /> : null}
      </g>
      <g fill="none" className="stroke-current" strokeWidth="1.6">
        <circle cx="12" cy="11" r="9" />
        <circle cx="22" cy="11" r="9" />
      </g>
    </svg>
  )
}
