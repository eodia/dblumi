import { useLayoutEffect, useRef, useState } from 'react'
import { createPortal } from 'react-dom'
import { matchSuggestions } from '@/lib/api-client/headers'
import { cn } from '@/lib/utils'

/** A text input with a list of suggestions under it (arrows, Enter or Tab to pick, Escape to close). */
export function AutocompleteInput({
  value,
  onChange,
  options,
  className,
  placeholder,
  disabled,
}: {
  value: string
  onChange: (v: string) => void
  options: string[]
  className?: string | undefined
  placeholder?: string | undefined
  disabled?: boolean | undefined
}) {
  const ref = useRef<HTMLInputElement>(null)
  const [open, setOpen] = useState(false)
  const [active, setActive] = useState(-1)
  const [box, setBox] = useState<{ left: number; top: number; width: number } | null>(null)
  const items = open ? matchSuggestions(options, value) : []
  const shown = items.length > 0

  useLayoutEffect(() => {
    if (!shown || !ref.current) return
    const r = ref.current.getBoundingClientRect()
    setBox({ left: r.left, top: r.bottom, width: r.width })
  }, [shown, value])

  const pick = (v: string) => {
    onChange(v)
    setOpen(false)
    setActive(-1)
  }

  return (
    <>
      <input
        ref={ref}
        className={className}
        value={value}
        disabled={disabled}
        placeholder={placeholder}
        spellCheck={false}
        autoComplete="off"
        role="combobox"
        aria-expanded={shown}
        aria-autocomplete="list"
        onFocus={() => setOpen(true)}
        onBlur={() => { setOpen(false); setActive(-1) }}
        onChange={(e) => { onChange(e.target.value); setOpen(true); setActive(-1) }}
        onKeyDown={(e) => {
          if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
            if (!open) { setOpen(true); return }
            if (!shown) return
            e.preventDefault()
            const step = e.key === 'ArrowDown' ? 1 : -1
            setActive((a) => (a + step + items.length) % items.length)
          } else if ((e.key === 'Enter' || e.key === 'Tab') && shown && active >= 0) {
            e.preventDefault()
            pick(items[active]!)
          } else if (e.key === 'Escape' && shown) {
            e.preventDefault()
            setOpen(false)
          }
        }}
      />
      {shown && box && createPortal(
        <div
          role="listbox"
          className="fixed z-[100] max-h-64 overflow-y-auto rounded-md border border-border bg-popover p-1 text-popover-foreground shadow-md"
          style={{ left: box.left, top: box.top + 2, minWidth: Math.max(box.width, 180) }}
        >
          {items.map((o, i) => (
            <div
              key={o}
              role="option"
              aria-selected={i === active}
              className={cn('cursor-default truncate rounded-sm px-2 py-1 font-mono text-xs', i === active ? 'bg-accent text-accent-foreground' : 'hover:bg-accent/60')}
              onMouseDown={(e) => { e.preventDefault(); pick(o) }}
              onMouseEnter={() => setActive(i)}
            >
              {o}
            </div>
          ))}
        </div>,
        document.body,
      )}
    </>
  )
}
