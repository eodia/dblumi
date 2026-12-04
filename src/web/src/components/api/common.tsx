import { useState, type ReactNode } from 'react'
import { Plus, Trash2, ListPlus, Table2 } from 'lucide-react'
import type { KV } from '@/lib/api-client/types'
import { Checkbox } from '@/components/ui/checkbox'
import { Button } from '@/components/ui/button'
import { useI18n } from '@/i18n'
import { cn } from '@/lib/utils'
import { HEADER_NAMES, headerValues } from '@/lib/api-client/headers'
import { AutocompleteInput } from './AutocompleteInput'
import { Tip } from '@/components/ui/tooltip'

export const selectClass =
  'h-7 rounded-md border border-input bg-background px-2 text-xs focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-ring'
export const cellInput =
  'h-7 w-full min-w-0 bg-transparent px-2 text-xs font-mono outline-none placeholder:text-text-muted/60 focus:bg-surface-raised disabled:opacity-60'
export const errorMessage = (e: unknown) => (e instanceof Error ? e.message : String(e))

export function methodClass(method: string): string {
  switch (method.toUpperCase()) {
    case 'GET': return 'text-emerald-500'
    case 'POST': return 'text-amber-500'
    case 'PUT': return 'text-blue-500'
    case 'PATCH': return 'text-violet-500'
    case 'DELETE': return 'text-red-500'
    default: return 'text-text-muted'
  }
}

export function MethodBadge({ method, className }: { method: string; className?: string | undefined }) {
  const m = method.toUpperCase()
  const short = m === 'DELETE' ? 'DEL' : m === 'OPTIONS' ? 'OPT' : m
  return <span className={cn('font-mono text-[9px] font-bold tracking-tight shrink-0 w-8', methodClass(m), className)}>{short}</span>
}

export function statusClass(status: number | null | undefined, error?: string | null | undefined): string {
  if (error || !status) return 'bg-destructive/15 text-destructive'
  if (status < 300) return 'bg-emerald-500/15 text-emerald-500'
  if (status < 400) return 'bg-blue-500/15 text-blue-500'
  if (status < 500) return 'bg-amber-500/15 text-amber-500'
  return 'bg-destructive/15 text-destructive'
}

export function formatBytes(n: number): string {
  if (n < 1024) return `${n} B`
  if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KB`
  return `${(n / 1024 / 1024).toFixed(1)} MB`
}

/** `name: value` lines, `//` for a disabled row. */
export function kvToBulk(rows: KV[]): string {
  return rows.map((r) => `${r.enabled ? '' : '//'}${r.name}: ${r.value}`).join('\n')
}

export function bulkToKv(text: string): KV[] {
  return text.split(/\r?\n/).filter((l) => l.trim()).map((line) => {
    let l = line.trim()
    const enabled = !l.startsWith('//')
    if (!enabled) l = l.slice(2).trim()
    const i = l.indexOf(':')
    return i < 0 ? { name: l, value: '', enabled } : { name: l.slice(0, i).trim(), value: l.slice(i + 1).trim(), enabled }
  })
}

/** A header row of an editable table. */
export function GridHead({ children }: { children: ReactNode }) {
  return <div className="flex items-center border-b border-border bg-surface-raised/50 text-[10px] uppercase tracking-wide text-text-muted">{children}</div>
}

/** Enabled / name / value rows: params, headers, form fields. */
export function KvTable({
  rows,
  onChange,
  readOnly = false,
  namePlaceholder,
  valuePlaceholder,
  bulk = true,
  headers = false,
  extra,
}: {
  rows: KV[]
  onChange: (rows: KV[]) => void
  readOnly?: boolean | undefined
  namePlaceholder?: string | undefined
  valuePlaceholder?: string | undefined
  bulk?: boolean | undefined
  /** Suggest common header names and their usual values. */
  headers?: boolean | undefined
  extra?: ReactNode
}) {
  const { t } = useI18n()
  const [bulkMode, setBulkMode] = useState(false)
  const [bulkText, setBulkText] = useState('')
  const set = (i: number, patch: Partial<KV>) => onChange(rows.map((r, j) => (j === i ? { ...r, ...patch } : r)))

  return (
    <div className="flex flex-col gap-1.5">
      <div className="flex items-center gap-1">
        {extra}
        <div className="flex-1" />
        {bulk && (
          <Button
            variant="ghost" size="sm" className="h-6 gap-1 px-2 text-[11px]"
            onClick={() => {
              if (!bulkMode) setBulkText(kvToBulk(rows))
              setBulkMode(!bulkMode)
            }}
          >
            {bulkMode ? <Table2 className="h-3 w-3" /> : <ListPlus className="h-3 w-3" />}
            {bulkMode ? t('api.kv.table') : t('api.kv.bulk')}
          </Button>
        )}
      </div>
      {bulkMode ? (
        <textarea
          value={bulkText}
          readOnly={readOnly}
          onChange={(e) => { setBulkText(e.target.value); onChange(bulkToKv(e.target.value)) }}
          placeholder={t('api.kv.bulkHint')}
          className="min-h-[160px] rounded-md border border-border bg-background p-2 font-mono text-xs outline-none focus:ring-1 focus:ring-ring"
        />
      ) : (
        <div className="rounded-md border border-border">
          <GridHead>
            <span className="w-8" />
            <span className="flex-1 px-2 py-1">{t('api.kv.name')}</span>
            <span className="flex-[2] px-2 py-1 border-l border-border">{t('api.kv.value')}</span>
            <span className="w-8" />
          </GridHead>
          {rows.map((r, i) => (
            <div key={i} className={cn('group flex items-center border-b border-border last:border-b-0', !r.enabled && 'opacity-60')}>
              <span className="flex w-8 justify-center">
                <Checkbox checked={r.enabled} disabled={readOnly} onCheckedChange={(v) => set(i, { enabled: v === true })} className="h-3.5 w-3.5" />
              </span>
              {headers ? (
                <>
                  <AutocompleteInput className={cn(cellInput, 'flex-1')} value={r.name} disabled={readOnly} placeholder={namePlaceholder} options={HEADER_NAMES} onChange={(name) => set(i, { name })} />
                  <AutocompleteInput className={cn(cellInput, 'flex-[2] border-l border-border')} value={r.value} disabled={readOnly} placeholder={valuePlaceholder} options={headerValues(r.name)} onChange={(value) => set(i, { value })} />
                </>
              ) : (
                <>
                  <input className={cn(cellInput, 'flex-1')} value={r.name} disabled={readOnly} placeholder={namePlaceholder} onChange={(e) => set(i, { name: e.target.value })} />
                  <input className={cn(cellInput, 'flex-[2] border-l border-border')} value={r.value} disabled={readOnly} placeholder={valuePlaceholder} onChange={(e) => set(i, { value: e.target.value })} />
                </>
              )}
              <span className="flex w-8 justify-center">
                {!readOnly && (
                  <Tip label={t('common.delete')}><button aria-label={t('common.delete')} className="rounded p-0.5 text-text-muted opacity-0 hover:text-destructive group-hover:opacity-100" onClick={() => onChange(rows.filter((_, j) => j !== i))}>
                    <Trash2 className="h-3 w-3" />
                  </button></Tip>
                )}
              </span>
            </div>
          ))}
          {!readOnly && (
            <button
              className="flex w-full items-center gap-1 px-2 py-1 text-[11px] text-text-muted hover:bg-surface-raised hover:text-foreground"
              onClick={() => onChange([...rows, { name: '', value: '', enabled: true }])}
            >
              <Plus className="h-3 w-3" />{t('api.kv.add')}
            </button>
          )}
        </div>
      )}
    </div>
  )
}
