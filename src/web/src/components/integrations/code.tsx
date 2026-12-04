import { useState, type ReactNode } from 'react'
import { Check, Copy } from 'lucide-react'
import { toast } from 'sonner'
import { useI18n } from '@/i18n'
import { cn, copyText } from '@/lib/utils'
import { Tip } from '@/components/ui/tooltip'
import type { Sample } from './snippets'

export function useCopy() {
  const { t } = useI18n()
  return async (text: string, message?: string) => {
    try {
      await copyText(text)
      toast.success(message ?? t('integrations.copied'))
    } catch {
      toast.error(t('integrations.copyFailed'))
    }
  }
}

export function CopyButton({ text, className, label, message }: { text: string; className?: string; label?: string; message?: string }) {
  const { t } = useI18n()
  const copy = useCopy()
  const [done, setDone] = useState(false)
  const button = (
    <button
      type="button"
      onClick={async () => {
        await copy(text, message)
        setDone(true)
        setTimeout(() => setDone(false), 1500)
      }}
      className={cn('inline-flex shrink-0 items-center gap-1.5 rounded-md px-2 py-1 text-xs transition-colors', className)}
      aria-label={label ?? t('integrations.copy')}
    >
      {done ? <Check className="size-3.5" /> : <Copy className="size-3.5" />}
      {label ? <span>{label}</span> : null}
    </button>
  )
  return label ? button : <Tip label={t('integrations.copy')}>{button}</Tip>
}

// A few colours are enough to read a request: strings, numbers, keywords, flags, comments.
// A comment starts a line or follows a space: `http://…` and `#anchor` stay as they are.
const TOKEN =
  /((?<=^|\s)(?:\/\/|#)[^\n]*)|("(?:[^"\\\n]|\\.)*"|'(?:[^'\\\n]|\\.)*'|`(?:[^`\\]|\\.)*`)|(\$\{?[A-Z_]+\}?)|(\s-{1,2}[A-Za-z-]+)|\b(curl|const|await|async|fetch|return|true|false|null|True|False|None|import|print|export|npx|claude|for|of|in)\b|(\b\d+(?:\.\d+)?\b)/gm

export function highlight(code: string): ReactNode[] {
  const out: ReactNode[] = []
  let last = 0
  let key = 0
  for (const m of code.matchAll(TOKEN)) {
    const index = m.index ?? 0
    if (index > last) out.push(code.slice(last, index))
    const [whole, comment, string, variable, flag, keyword, number] = m
    const cls = comment
      ? 'italic text-zinc-500'
      : string
        ? 'text-emerald-300'
        : variable
          ? 'text-amber-300'
          : flag
            ? 'text-sky-300'
            : keyword
              ? 'text-violet-300'
              : number
                ? 'text-orange-300'
                : ''
    out.push(
      <span key={key++} className={cls}>
        {whole}
      </span>,
    )
    last = index + whole.length
  }
  if (last < code.length) out.push(code.slice(last))
  return out
}

/** Code panels stay dark in both themes, like a terminal. */
export const codePanel = 'overflow-hidden rounded-xl border border-white/10 bg-[#0d0e10] text-zinc-200 shadow-sm'
const copyOnDark = 'text-zinc-400 hover:bg-white/10 hover:text-zinc-100'

export function CodeBlock({ code, title, className }: { code: string; title?: string | undefined; className?: string }) {
  return (
    <div className={cn(codePanel, className)}>
      <div className="flex h-9 items-center gap-2 border-b border-white/10 px-3">
        <span className="flex-1 truncate font-mono text-[11px] text-zinc-500">{title ?? ''}</span>
        <CopyButton text={code} className={copyOnDark} />
      </div>
      <pre className="overflow-x-auto p-4 font-mono text-[12px] leading-relaxed">
        <code>{highlight(code)}</code>
      </pre>
    </div>
  )
}

/** Tabs over code samples, on the dark panel; the file a sample goes in shows under the tabs. */
export function CodeTabs({ samples, className, title }: { samples: readonly Sample[]; className?: string; title?: string }) {
  const [active, setActive] = useState(samples[0]?.id ?? '')
  const current = samples.find((s) => s.id === active) ?? samples[0]
  if (!current) return null
  return (
    <div className={cn(codePanel, className)}>
      {title && <div className="border-b border-white/10 px-3 pt-2.5 pb-2 text-[11px] font-semibold tracking-wide text-zinc-500 uppercase">{title}</div>}
      <div className="flex h-10 items-center gap-1 overflow-x-auto border-b border-white/10 px-2">
        {samples.map((s) => (
          <button
            key={s.id}
            type="button"
            onClick={() => setActive(s.id)}
            className={cn(
              'shrink-0 rounded-md px-2.5 py-1 text-xs font-medium transition-colors',
              s.id === current.id ? 'bg-white/10 text-zinc-100' : 'text-zinc-500 hover:text-zinc-200',
            )}
          >
            {s.label}
          </button>
        ))}
        <span className="flex-1" />
        <CopyButton text={current.code} className={copyOnDark} />
      </div>
      {current.file && <div className="border-b border-white/5 px-4 py-1.5 font-mono text-[11px] text-zinc-500">{current.file}</div>}
      <pre className="overflow-x-auto p-4 font-mono text-[12px] leading-relaxed">
        <code>{highlight(current.code)}</code>
      </pre>
    </div>
  )
}

/** A one-line value (URL, header) with a copy button, on the page's own colours. */
export function InlineCode({ value, className }: { value: string; className?: string }) {
  return (
    <div className={cn('flex min-w-0 items-center gap-2 rounded-lg border border-border-subtle bg-surface-raised py-1 pr-1 pl-3', className)}>
      <code className="min-w-0 flex-1 truncate font-mono text-[12.5px] text-foreground">{value}</code>
      <CopyButton text={value} className="text-text-muted hover:bg-surface-overlay hover:text-foreground" />
    </div>
  )
}

/** The article, with its code samples on the right on wide screens (below otherwise). */
export function DocColumns({ children, aside }: { children: ReactNode; aside?: ReactNode }) {
  return (
    <div className={cn('mx-auto grid w-full gap-8 px-6 py-8 lg:px-10', aside ? 'max-w-6xl xl:grid-cols-[minmax(0,1fr)_minmax(0,27rem)]' : 'max-w-4xl')}>
      <div className="min-w-0">{children}</div>
      {aside && <aside className="min-w-0 space-y-4 xl:sticky xl:top-8 xl:self-start">{aside}</aside>}
    </div>
  )
}

/** A translated sentence with an element where its `{name}` stands. */
export function around(sentence: string, name: string, element: ReactNode): ReactNode {
  const [before, after] = sentence.split(`{${name}}`)
  return (
    <>
      {before}
      {element}
      {after}
    </>
  )
}

/** The head of an article: eyebrow, title, lead. */
export function DocHeader({ eyebrow, title, children }: { eyebrow: ReactNode; title: ReactNode; children?: ReactNode }) {
  return (
    <header className="space-y-3">
      <div className="text-[11px] font-semibold tracking-wider text-primary uppercase">{eyebrow}</div>
      <h1 className="text-2xl font-semibold tracking-tight text-foreground">{title}</h1>
      {children}
    </header>
  )
}

/** A titled block of the article. */
export function Section({ title, children, className, aside }: { title: ReactNode; children: ReactNode; className?: string; aside?: ReactNode }) {
  return (
    <section className={cn('space-y-3', className)}>
      <div className="flex items-center gap-2">
        <h3 className="flex-1 text-[11px] font-semibold tracking-wider text-text-muted uppercase">{title}</h3>
        {aside}
      </div>
      {children}
    </section>
  )
}

/** A short note: an information or a warning. */
export function Callout({ icon, tone = 'info', children }: { icon: ReactNode; tone?: 'info' | 'warning'; children: ReactNode }) {
  return (
    <div
      className={cn(
        'flex gap-3 rounded-lg border px-3.5 py-3 text-[13px] leading-relaxed',
        tone === 'warning' ? 'border-warning/30 bg-warning/10 text-foreground' : 'border-border-subtle bg-surface-raised text-text-secondary',
      )}
    >
      <span className={cn('mt-0.5 shrink-0 [&_svg]:size-4', tone === 'warning' ? 'text-warning' : 'text-primary')}>{icon}</span>
      <div className="min-w-0 space-y-1">{children}</div>
    </div>
  )
}
