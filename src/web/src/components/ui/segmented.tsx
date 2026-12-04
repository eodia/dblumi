import type { ReactNode } from 'react'
import { cn } from '@/lib/utils'

export type SegmentedItem<T extends string> = { value: T; label: ReactNode }

/** A row of mutually exclusive buttons (segmented button), used instead of underline tabs in toolbars. */
export function Segmented<T extends string>({ items, value, onChange, className, size = 'sm' }: {
  items: SegmentedItem<T>[]
  value: T
  onChange: (value: T) => void
  className?: string
  size?: 'xs' | 'sm'
}) {
  return (
    <div role="tablist" className={cn('inline-flex shrink-0 items-center gap-0.5 rounded-md border border-border bg-surface-raised/60 p-0.5', className)}>
      {items.map((x) => {
        const active = x.value === value
        return (
          <button
            key={x.value}
            type="button"
            role="tab"
            aria-selected={active}
            onClick={(e) => { e.currentTarget.scrollIntoView({ block: 'nearest', inline: 'nearest' }); onChange(x.value) }}
            className={cn(
              'flex items-center gap-1 whitespace-nowrap rounded font-medium transition-colors focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-ring',
              size === 'xs' ? 'h-5 px-1.5 text-[11px]' : 'h-6 px-2 text-[11px]',
              active ? 'bg-background text-foreground shadow-sm ring-1 ring-border' : 'text-text-muted hover:bg-background/60 hover:text-foreground',
            )}
          >
            {x.label}
          </button>
        )
      })}
    </div>
  )
}
