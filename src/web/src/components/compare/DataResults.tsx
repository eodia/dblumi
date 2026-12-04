import { useMemo, useState } from 'react'
import { AlertCircle, AlertTriangle, ChevronDown, ChevronRight } from 'lucide-react'
import type { DataCompareResult, DataSample, TableDataResult } from '@/api/compare'
import { useI18n, type TranslationKey } from '@/i18n'
import { cn } from '@/lib/utils'
import { Tip } from '@/components/ui/tooltip'
import { Checkbox } from '@/components/ui/checkbox'
import { RiskBadge } from './SchemaResults'
import { maxRisk, objectKey, risksByObject, statementsForObjects, type RiskLevel } from './risk'

const formatValue = (v: unknown) => {
  if (v === null || v === undefined) return 'NULL'
  if (typeof v === 'object') return JSON.stringify(v)
  return String(v)
}

const KIND_CLASSES: Record<DataSample['kind'], string> = {
  onlyInSource: 'text-emerald-500',
  onlyInTarget: 'text-red-500',
  different: 'text-amber-500',
}

function Count({ label, value, className }: { label: string; value: number; className?: string }) {
  return (
    <span className={cn('flex flex-col items-end leading-tight', value === 0 && 'opacity-50')}>
      <span className={cn('text-xs font-semibold tabular-nums', className)}>{value.toLocaleString()}</span>
      <span className="text-[9px] text-text-muted whitespace-nowrap">{label}</span>
    </span>
  )
}

function Samples({ table }: { table: TableDataResult }) {
  const { t } = useI18n()
  if (table.samples.length === 0) return null
  return (
    <div className="flex flex-col gap-1 pt-1">
      <span className="text-[10px] font-medium uppercase tracking-wide text-text-muted">{t('compare.samples')}</span>
      <div className="border border-border rounded overflow-auto max-h-64">
        <table className="w-full text-[11px] font-mono">
          <thead className="bg-surface sticky top-0 text-text-muted text-[10px]">
            <tr>
              <th className="text-left px-2 py-1 font-medium">{t('compare.key')}</th>
              <th className="text-left px-2 py-1 font-medium">{t('compare.column')}</th>
              <th className="text-left px-2 py-1 font-medium">{t('compare.source')}</th>
              <th className="text-left px-2 py-1 font-medium">{t('compare.target')}</th>
            </tr>
          </thead>
          <tbody className="divide-y divide-border/50">
            {table.samples.map((s, i) => {
              const key = Object.entries(s.key).map(([k, v]) => `${k}=${formatValue(v)}`).join(', ')
              const cols = s.kind === 'different' ? s.columns : s.columns.slice(0, 1)
              return cols.map((c, j) => (
                <tr key={`${i}-${c.name}`} className="align-top">
                  {j === 0 && (
                    <td rowSpan={cols.length} className="px-2 py-1">
                      <span className="block">{key}</span>
                      <span className={cn('text-[9px] font-sans', KIND_CLASSES[s.kind])}>{t(`compare.${s.kind}` as TranslationKey)}</span>
                    </td>
                  )}
                  <td className="px-2 py-1 text-text-muted">{s.kind === 'different' ? c.name : '—'}</td>
                  <td className="px-2 py-1 break-all">{s.kind === 'onlyInTarget' ? '—' : s.kind === 'different' ? formatValue(c.source) : t('compare.rowPresent')}</td>
                  <td className="px-2 py-1 break-all">{s.kind === 'onlyInSource' ? '—' : s.kind === 'different' ? formatValue(c.target) : t('compare.rowPresent')}</td>
                </tr>
              ))
            })}
          </tbody>
        </table>
      </div>
    </div>
  )
}

type RowProps = {
  table: TableDataResult
  info: { count: number; risk: RiskLevel | null } | undefined
  included: boolean
  onInclude: (on: boolean) => void
}

function TableRow({ table, info, included, onInclude }: RowProps) {
  const { t } = useI18n()
  const changed = table.different + table.onlyInSource + table.onlyInTarget
  const [open, setOpen] = useState(changed > 0 && changed < 1000)
  if (table.status === 'error') {
    return (
      <div className="flex items-center gap-2 px-3 py-2 text-xs">
        <AlertCircle className="h-3.5 w-3.5 text-destructive shrink-0" />
        <span className="font-mono">{table.name}</span>
        <span className="text-destructive text-[11px] truncate">{table.error}</span>
      </div>
    )
  }
  return (
    <div className="flex flex-col px-3 py-2 gap-1">
      <div className="flex items-center gap-2">
        {info ? (
          <Tip label={t('compare.engine.include')}>
            <span className="flex">
              <Checkbox checked={included} onCheckedChange={(v) => onInclude(v === true)} aria-label={t('compare.engine.include')} />
            </span>
          </Tip>
        ) : (
          <span className="w-4 shrink-0" />
        )}
      <button className="flex items-center gap-2 text-left flex-1 min-w-0" onClick={() => setOpen(!open)}>
        {open ? <ChevronDown className="h-3 w-3 shrink-0" /> : <ChevronRight className="h-3 w-3 shrink-0" />}
        <span className={cn('font-mono text-xs flex-1 truncate', info && !included && 'text-text-muted line-through')}>{table.name}</span>
        {info && <span className="text-[10px] text-text-muted whitespace-nowrap">{t('compare.engine.statements', { count: info.count })}</span>}
        {info?.risk && <RiskBadge level={info.risk} />}
        {table.truncated && (
          <Tip label={t('compare.truncated')}><span><AlertTriangle className="h-3.5 w-3.5 text-amber-500" /></span></Tip>
        )}
        <span className="flex gap-4">
          <Count label={t('compare.identical')} value={table.identical} />
          <Count label={t('compare.different')} value={table.different} className="text-amber-500" />
          <Count label={t('compare.onlyInSource')} value={table.onlyInSource} className="text-emerald-500" />
          <Count label={t('compare.onlyInTarget')} value={table.onlyInTarget} className="text-red-500" />
        </span>
      </button>
      </div>
      {open && (
        <div className="pl-5 flex flex-col gap-1 text-[11px]">
          <span className="text-text-muted">
            {t('compare.rowsRead', { source: table.sourceRows.toLocaleString(), target: table.targetRows.toLocaleString() })}
            {' · '}{t('compare.key')} : <span className="font-mono">{table.key.join(', ')}</span>
          </span>
          {table.truncated && <span className="text-amber-500">{t('compare.truncated')}</span>}
          {table.columnDifferences.length > 0 && (
            <span>
              <span className="text-text-muted">{t('compare.columnDiffs')} : </span>
              {table.columnDifferences.map((c) => (
                <span key={c.name} className="font-mono mr-2">{c.name} <span className="text-amber-500">({c.count})</span></span>
              ))}
            </span>
          )}
          {table.sourceOnlyColumns.length > 0 && (
            <span className="text-text-muted">{t('compare.sourceOnlyColumns', { columns: table.sourceOnlyColumns.join(', ') })}</span>
          )}
          {table.targetOnlyColumns.length > 0 && (
            <span className="text-text-muted">{t('compare.targetOnlyColumns', { columns: table.targetOnlyColumns.join(', ') })}</span>
          )}
          <Samples table={table} />
        </div>
      )}
    </div>
  )
}

type Props = {
  result: DataCompareResult
  /** The tables whose statements are kept (names), `null`: all of them. Uncontrolled without `onObjectsChange`. */
  objects?: string[] | null | undefined
  onObjectsChange?: ((objects: string[] | null) => void) | undefined
}

/** Per-table counts, samples, statements and risks of a data comparison, with the tables to keep in the script. */
export function DataResults({ result, objects: objectsProp, onObjectsChange }: Props) {
  const { t } = useI18n()
  const [ownObjects, setOwnObjects] = useState<string[] | null>(null)
  const objects = onObjectsChange ? (objectsProp ?? null) : ownObjects
  const setObjects = onObjectsChange ?? setOwnObjects
  const statements = useMemo(() => result.statements ?? [], [result])
  const risks = useMemo(() => risksByObject(statements), [statements])
  const withStatements = useMemo(
    () => result.tables.filter((x) => risks.has(objectKey(result.targetSchema, x.name))).map((x) => x.name),
    [result, risks],
  )
  const included = new Set(objects ?? withStatements)
  const kept = statementsForObjects(statements, objects, result.targetSchema)
  const risk = maxRisk(kept)
  const setIncluded = (next: Set<string>) => setObjects(withStatements.every((n) => next.has(n)) ? null : withStatements.filter((n) => next.has(n)))
  const toggle = (name: string, on: boolean) => {
    const next = new Set(included)
    if (on) next.add(name)
    else next.delete(name)
    setIncluded(next)
  }
  return (
    <div className="flex flex-col gap-2 h-full min-h-0">
      {withStatements.length > 0 && (
        <div className="flex items-center gap-2 text-[11px] text-text-muted flex-wrap">
          <span>{t('compare.engine.selectedTables', { selected: withStatements.filter((n) => included.has(n)).length, count: withStatements.length })}</span>
          <span>·</span>
          <span>{t('compare.engine.statements', { count: kept.length })}</span>
          {risk && <RiskBadge level={risk} />}
          <button className="text-primary hover:underline" onClick={() => setIncluded(new Set(withStatements))}>{t('compare.selectAll')}</button>
          <button className="text-primary hover:underline" onClick={() => setIncluded(new Set())}>{t('compare.deselectAll')}</button>
        </div>
      )}
      <div className="border border-border rounded-md overflow-y-auto divide-y divide-border flex-1 min-h-0">
        {result.tables.map((table) => (
          <TableRow
            key={table.name}
            table={table}
            info={risks.get(objectKey(result.targetSchema, table.name))}
            included={included.has(table.name)}
            onInclude={(on) => toggle(table.name, on)}
          />
        ))}
      </div>
    </div>
  )
}
