import { useRef, useState, type MouseEvent, type ReactNode } from 'react'
import { createPortal } from 'react-dom'
import { useI18n } from '@/i18n'
import type { KV } from '@/lib/api-client/types'
import { findVariables, interpolate, isDynamicVariable } from '@/lib/api-client/interpolate'
import { cn } from '@/lib/utils'
import { Tip } from '@/components/ui/tooltip'

function safeDecode(s: string): string {
  try { return decodeURIComponent(s.replace(/\+/g, ' ')) } catch { return s }
}

/** The URL shown to the user: the spec's url with the enabled params appended. */
export function displayUrl(url: string, params: KV[]): string {
  const enabled = params.filter((p) => p.enabled && p.name)
  if (!enabled.length) return url
  const q = enabled.map((p) => (p.value === '' ? p.name : `${p.name}=${p.value}`)).join('&')
  return `${url}${url.includes('?') ? '&' : '?'}${q}`
}

/** Splits a typed URL into its base and its query params (disabled params are kept). */
export function splitUrl(text: string, params: KV[]): { url: string; params: KV[] } {
  const disabled = params.filter((p) => !p.enabled)
  const enabled = params.filter((p) => p.enabled)
  const hash = text.indexOf('#')
  const beforeHash = hash >= 0 ? text.slice(0, hash) : text
  const qi = beforeHash.indexOf('?')
  if (qi < 0) return { url: text, params: disabled }
  const base = beforeHash.slice(0, qi) + (hash >= 0 ? text.slice(hash) : '')
  const parsed: KV[] = beforeHash.slice(qi + 1).split('&').filter((s) => s !== '').map((pair, i) => {
    const eq = pair.indexOf('=')
    const name = safeDecode(eq < 0 ? pair : pair.slice(0, eq))
    const value = eq < 0 ? '' : safeDecode(pair.slice(eq + 1))
    const prev = enabled[i]
    return prev?.description ? { name, value, enabled: true, description: prev.description } : { name, value, enabled: true }
  })
  return { url: base, params: [...parsed, ...disabled] }
}

const MASK_CHAR = '•'

/** Text with its `{{variables}}` coloured: known in green, unknown in red; `masked` hides the rest. */
export function VarHighlight({ text, vars, masked }: { text: string; vars: Record<string, string>; masked?: boolean | undefined }): ReactNode {
  const parts: ReactNode[] = []
  const re = /\{\{\s*([^{}\s]+)\s*\}\}/g
  const plain = (s: string) => (masked ? MASK_CHAR.repeat(s.length) : s)
  let last = 0
  let m: RegExpExecArray | null
  let k = 0
  while ((m = re.exec(text))) {
    if (m.index > last) parts.push(<span key={k++}>{plain(text.slice(last, m.index))}</span>)
    const name = m[1]!
    const known = Object.prototype.hasOwnProperty.call(vars, name) || isDynamicVariable(name)
    parts.push(<span key={k++} data-var={name} className={known ? 'text-emerald-500' : 'text-destructive'}>{m[0]}</span>)
    last = m.index + m[0].length
  }
  if (last < text.length) parts.push(<span key={k++}>{plain(text.slice(last))}</span>)
  return <>{parts}</>
}

/** The value of a hovered `{{variable}}`, under it. */
function VarTooltip({ name, vars, left, top }: { name: string; vars: Record<string, string>; left: number; top: number }) {
  const { t } = useI18n()
  const known = Object.prototype.hasOwnProperty.call(vars, name)
  const dynamic = !known && isDynamicVariable(name)
  const value = vars[name]
  return createPortal(
    <div
      role="tooltip"
      className="pointer-events-none fixed z-[100] max-w-[420px] rounded-md border border-border bg-popover px-2.5 py-1.5 text-xs text-popover-foreground shadow-md animate-in fade-in-0 zoom-in-95"
      style={{ left, top: top + 6 }}
    >
      <div className={cn('font-mono font-medium', known || dynamic ? 'text-emerald-500' : 'text-destructive')}>{name}</div>
      {known ? (
        value ? <div className="mt-0.5 break-all font-mono">{value}</div> : <div className="mt-0.5 italic text-muted-foreground">{t('api.var.empty')}</div>
      ) : (
        <div className="mt-0.5 text-muted-foreground">{t(dynamic ? 'api.var.dynamic' : 'api.var.undefined')}</div>
      )}
    </div>,
    document.body,
  )
}

/** An input whose `{{variables}}` are highlighted; hovering one shows its value, the field its resolved text. */
export function VarInput({
  value,
  onChange,
  vars,
  placeholder,
  className,
  readOnly,
  onEnter,
  masked,
}: {
  value: string
  onChange: (v: string) => void
  vars: Record<string, string>
  placeholder?: string | undefined
  className?: string | undefined
  readOnly?: boolean | undefined
  onEnter?: (() => void) | undefined
  /** Literal text shown as bullets, never copied nor shown in a tooltip (`{{variables}}` stay readable). */
  masked?: boolean | undefined
}) {
  const ref = useRef<HTMLInputElement>(null)
  const overlay = useRef<HTMLDivElement>(null)
  const [scroll, setScroll] = useState(0)
  const [hover, setHover] = useState<{ name: string; left: number; top: number } | null>(null)
  const hasVars = findVariables(value).length > 0
  const resolved = hasVars && !masked ? interpolate(value, vars) : ''

  // The overlay ignores the pointer (the input sits above it): find the hovered variable by its box.
  const onMouseMove = (e: MouseEvent<HTMLDivElement>) => {
    const spans = overlay.current?.querySelectorAll<HTMLElement>('[data-var]') ?? []
    for (const s of spans) {
      const r = s.getBoundingClientRect()
      if (e.clientX >= r.left && e.clientX <= r.right && e.clientY >= r.top && e.clientY <= r.bottom) {
        const name = s.dataset.var!
        if (hover?.name !== name || hover.left !== r.left) setHover({ name, left: r.left, top: r.bottom })
        return
      }
    }
    if (hover) setHover(null)
  }

  return (
    <Tip label={hover ? undefined : resolved || undefined}><div
      className={cn('relative min-w-0 flex-1 overflow-hidden rounded-md border border-input bg-background focus-within:ring-1 focus-within:ring-ring', className)}
      onMouseMove={hasVars && !masked ? onMouseMove : undefined}
      onMouseLeave={() => setHover(null)}
    >
      {hover && <VarTooltip name={hover.name} vars={vars} left={hover.left} top={hover.top} />}
      <div
        ref={overlay}
        aria-hidden
        className="pointer-events-none absolute inset-0 flex items-center whitespace-pre px-2 font-mono text-xs"
        style={{ transform: `translateX(${-scroll}px)` }}
      >
        <VarHighlight text={value} vars={vars} masked={masked} />
      </div>
      <input
        ref={ref}
        value={value}
        readOnly={readOnly}
        placeholder={placeholder}
        spellCheck={false}
        autoComplete={masked ? 'off' : undefined}
        onCopy={masked ? (e) => e.preventDefault() : undefined}
        onCut={masked ? (e) => e.preventDefault() : undefined}
        onDragStart={masked ? (e) => e.preventDefault() : undefined}
        onChange={(e) => onChange(e.target.value)}
        onScroll={(e) => setScroll(e.currentTarget.scrollLeft)}
        onKeyUp={(e) => setScroll(e.currentTarget.scrollLeft)}
        onKeyDown={(e) => { if (e.key === 'Enter' && !e.ctrlKey && !e.metaKey && onEnter) { e.preventDefault(); onEnter() } }}
        className="relative h-full w-full bg-transparent px-2 font-mono text-xs text-transparent caret-foreground outline-none placeholder:text-text-muted/60 selection:bg-primary/30 selection:text-transparent"
      />
    </div></Tip>
  )
}
