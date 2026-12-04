import { useMemo, useState, type ReactNode } from 'react'
import { Eye, Hash, ListOrdered, Table2 } from 'lucide-react'
import { Checkbox } from '@/components/ui/checkbox'
import type {
  ColumnDiff,
  CompareCheck,
  CompareColumn,
  CompareEnum,
  CompareForeignKey,
  CompareIndex,
  ComparePrimaryKey,
  CompareSequence,
  CompareStatus,
  ItemDiff,
  SchemaCompareResult,
  TableDiff,
  ViewDiff,
} from '@/api/compare'
import { useI18n, type TranslationKey } from '@/i18n'
import { cn } from '@/lib/utils'
import { Tip } from '@/components/ui/tooltip'
import { objectKey, risksByObject, statementsForObjects, type RiskLevel } from './risk'

const STATUS_CLASSES: Record<CompareStatus, string> = {
  added: 'bg-emerald-500/15 text-emerald-500',
  removed: 'bg-red-500/15 text-red-500',
  modified: 'bg-amber-500/15 text-amber-500',
  identical: 'bg-surface-raised text-text-muted',
}

const ROW_CLASSES: Record<CompareStatus, string> = {
  added: 'bg-emerald-500/5',
  removed: 'bg-red-500/5',
  modified: 'bg-amber-500/5',
  identical: '',
}

export function StatusBadge({ status }: { status: CompareStatus }) {
  const { t } = useI18n()
  return (
    <Tip label={t(`compare.statusHint.${status}` as TranslationKey)}><span className={cn('text-[9px] font-medium rounded px-1.5 py-0.5 leading-none whitespace-nowrap', STATUS_CLASSES[status])}
>
      {t(`compare.status.${status}` as TranslationKey)}
    </span></Tip>
  )
}

const RISK_CLASSES: Record<RiskLevel, string> = {
  danger: 'bg-red-500/15 text-red-500',
  warning: 'bg-amber-500/15 text-amber-500',
  info: 'bg-blue-500/15 text-blue-400',
}

/** The most severe risk of an object's statements. */
export function RiskBadge({ level }: { level: RiskLevel }) {
  const { t } = useI18n()
  return (
    <Tip label={t('compare.engine.riskHint', { level: t(`compare.apply.risk.${level}` as TranslationKey) })}>
      <span className={cn('text-[9px] font-medium rounded px-1.5 py-0.5 leading-none whitespace-nowrap uppercase', RISK_CLASSES[level])}>
        {t(`compare.apply.risk.${level}` as TranslationKey)}
      </span>
    </Tip>
  )
}

const columnSql = (c: CompareColumn | null) => {
  if (!c) return ''
  let s = c.dataType
  if (c.collation) s += ` COLLATE ${c.collation}`
  if (c.generated) s += ` GENERATED AS (${c.generated.expression}) ${c.generated.stored ? 'STORED' : 'VIRTUAL'}`
  if (!c.nullable) s += ' NOT NULL'
  if (c.default) s += ` DEFAULT ${c.default}`
  if (c.onUpdate) s += ` ON UPDATE ${c.onUpdate}`
  if (c.autoIncrement) s += ` ${c.autoIncrement.toUpperCase()}`
  if (c.comment) s += ` -- ${c.comment}`
  return s
}

const checkSql = (c: CompareCheck | null) => (c ? `CHECK (${c.expression})` : '')
const enumSql = (e: CompareEnum | null) => (e ? `ENUM (${e.values.map((v) => `'${v}'`).join(', ')})` : '')
const sequenceSql = (q: CompareSequence | null) => {
  if (!q) return ''
  const parts = [q.dataType ? `AS ${q.dataType}` : '']
  if (q.increment != null) parts.push(`INCREMENT BY ${q.increment}`)
  if (q.minValue != null) parts.push(`MINVALUE ${q.minValue}`)
  if (q.maxValue != null) parts.push(`MAXVALUE ${q.maxValue}`)
  if (q.start != null) parts.push(`START WITH ${q.start}`)
  parts.push(q.cycle ? 'CYCLE' : 'NO CYCLE')
  return parts.filter(Boolean).join(' ')
}

const pkSql = (pk: ComparePrimaryKey | null) => (pk ? `(${pk.columns.join(', ')})${pk.name ? ` ${pk.name}` : ''}` : '')

const indexSql = (i: CompareIndex | null) => {
  if (!i) return ''
  const kind = i.constraint ? 'UNIQUE CONSTRAINT' : `${i.unique ? 'UNIQUE ' : ''}${i.method ? `${i.method} ` : ''}INDEX`
  return `${kind} (${i.columns.join(', ')})${i.predicate ? ` WHERE ${i.predicate}` : ''}`
}

const fkSql = (f: CompareForeignKey | null) => {
  if (!f) return ''
  const ref = `${f.refSchema ? `${f.refSchema}.` : ''}${f.refTable}`
  return `(${f.columns.join(', ')}) → ${ref} (${f.refColumns.join(', ')})${f.onDelete ? ` ON DELETE ${f.onDelete}` : ''}${f.onUpdate ? ` ON UPDATE ${f.onUpdate}` : ''}`
}

/** One line of the side-by-side comparison. */
function DiffRow({ name, status, source, target, changes }: { name: string; status: CompareStatus; source: string; target: string; changes?: string[] | undefined }) {
  const { t } = useI18n()
  return (
    <div className={cn('grid grid-cols-[minmax(120px,0.8fr)_1fr_1fr_auto] gap-2 px-2 py-1 text-[11px] items-start', ROW_CLASSES[status])}>
      <Tip label={name}><span className="font-mono truncate">{name}</span></Tip>
      <span className={cn('font-mono break-all', !source && 'text-text-muted italic')}>{source || '—'}</span>
      <span className={cn('font-mono break-all', !target && 'text-text-muted italic')}>{target || '—'}</span>
      <span className="flex flex-col items-end gap-0.5">
        <StatusBadge status={status} />
        {changes && changes.length > 0 && (
          <span className="text-[9px] text-text-muted whitespace-nowrap">
            {changes.map((c) => t(`compare.change.${c}` as TranslationKey)).join(', ')}
          </span>
        )}
      </span>
    </div>
  )
}

function Section({ title, children }: { title: string; children: ReactNode }) {
  return (
    <div className="flex flex-col">
      <div className="px-2 py-1 text-[10px] font-medium uppercase tracking-wide text-text-muted bg-surface sticky top-0">{title}</div>
      <div className="divide-y divide-border/50">{children}</div>
    </div>
  )
}

function TableDetail({ table }: { table: TableDiff }) {
  const { t } = useI18n()
  const items = <T,>(list: ItemDiff<T>[], render: (x: T | null) => string) =>
    list.map((i) => <DiffRow key={`${i.status}-${i.name}`} name={i.name} status={i.status} source={render(i.source)} target={render(i.target)} />)
  return (
    <div className="flex flex-col gap-2">
      <div className="grid grid-cols-[minmax(120px,0.8fr)_1fr_1fr_auto] gap-2 px-2 text-[10px] font-medium text-text-muted">
        <span>{t('compare.object')}</span>
        <span>{t('compare.source')}</span>
        <span>{t('compare.target')}</span>
        <span />
      </div>
      <Section title={t('compare.columns')}>
        {table.columns.map((c: ColumnDiff) => (
          <DiffRow key={c.name} name={c.name} status={c.status} source={columnSql(c.source)} target={columnSql(c.target)} changes={c.changes} />
        ))}
      </Section>
      {table.primaryKey && (
        <Section title={t('compare.primaryKey')}>
          <DiffRow name={table.primaryKey.name} status={table.primaryKey.status} source={pkSql(table.primaryKey.source)} target={pkSql(table.primaryKey.target)} />
        </Section>
      )}
      {table.indexes.length > 0 && <Section title={t('compare.indexes')}>{items(table.indexes, indexSql)}</Section>}
      {table.foreignKeys.length > 0 && <Section title={t('compare.foreignKeys')}>{items(table.foreignKeys, fkSql)}</Section>}
      {table.checks?.length > 0 && <Section title={t('compare.engine.checks')}>{items(table.checks, checkSql)}</Section>}
      {table.comment && (
        <Section title={t('compare.engine.comment')}>
          <DiffRow name={t('compare.engine.comment')} status={table.comment.status} source={table.comment.source ?? ''} target={table.comment.target ?? ''} />
        </Section>
      )}
    </div>
  )
}

function ViewDetail({ view }: { view: ViewDiff }) {
  const { t } = useI18n()
  return (
    <div className="grid grid-cols-2 gap-2 h-full min-h-0">
      {(['source', 'target'] as const).map((side) => (
        <div key={side} className="flex flex-col min-h-0">
          <span className="text-[10px] font-medium text-text-muted pb-1">{t(`compare.${side}`)}</span>
          <pre className={cn('flex-1 overflow-auto rounded border border-border p-2 text-[11px] font-mono whitespace-pre-wrap', view.status !== 'identical' && 'bg-amber-500/5')}>
            {view[side] ?? '—'}
          </pre>
        </div>
      ))}
    </div>
  )
}

type Kind = 'table' | 'view' | 'enum' | 'sequence'
type Selection = { kind: Kind; name: string } | null

const KIND_ICONS: Record<Kind, ReactNode> = {
  table: <Table2 className="h-3 w-3 text-primary/60 shrink-0" />,
  view: <Eye className="h-3 w-3 text-blue-400/60 shrink-0" />,
  enum: <ListOrdered className="h-3 w-3 text-violet-400/60 shrink-0" />,
  sequence: <Hash className="h-3 w-3 text-teal-400/60 shrink-0" />,
}

type Props = {
  result: SchemaCompareResult
  /** The objects included in the script (names), `null`: all of them. Uncontrolled without `onObjectsChange`. */
  objects?: string[] | null | undefined
  onObjectsChange?: ((objects: string[] | null) => void) | undefined
}

/** The objects of a schema comparison, their inclusion in the script, their risks and the detail of the selected one. */
export function SchemaResults({ result, objects: objectsProp, onObjectsChange }: Props) {
  const { t } = useI18n()
  const [hideIdentical, setHideIdentical] = useState(true)
  const [ownObjects, setOwnObjects] = useState<string[] | null>(null)
  const objects = onObjectsChange ? (objectsProp ?? null) : ownObjects
  const setObjects = onObjectsChange ?? setOwnObjects
  const enums = useMemo(() => result.diff.enums ?? [], [result])
  const sequences = useMemo(() => result.diff.sequences ?? [], [result])
  const groups = useMemo(
    () =>
      [
        { kind: 'table' as const, title: t('compare.tables'), list: result.diff.tables },
        { kind: 'view' as const, title: t('compare.views'), list: result.diff.views },
        { kind: 'enum' as const, title: t('compare.engine.enums'), list: enums },
        { kind: 'sequence' as const, title: t('compare.engine.sequences'), list: sequences },
      ].map((g) => ({ ...g, list: (g.list as Array<{ name: string; status: CompareStatus }>).filter((x) => !hideIdentical || x.status !== 'identical') })),
    [result, enums, sequences, hideIdentical, t],
  )
  const [selected, setSelected] = useState<Selection>(() => {
    for (const [kind, list] of [['table', result.diff.tables], ['view', result.diff.views], ['enum', enums], ['sequence', sequences]] as const) {
      const first = (list as Array<{ name: string; status: CompareStatus }>).find((x) => x.status !== 'identical')
      if (first) return { kind, name: first.name }
    }
    return null
  })
  const changed = useMemo(
    () => [...result.diff.tables, ...result.diff.views, ...enums, ...sequences].filter((x) => x.status !== 'identical').map((x) => x.name),
    [result, enums, sequences],
  )
  const included = useMemo(() => new Set(objects ?? changed), [objects, changed])
  const risks = useMemo(() => risksByObject(result.statements ?? []), [result])
  const table = selected?.kind === 'table' ? result.diff.tables.find((x) => x.name === selected.name) : undefined
  const view = selected?.kind === 'view' ? result.diff.views.find((x) => x.name === selected.name) : undefined
  const enumDiff = selected?.kind === 'enum' ? enums.find((x) => x.name === selected.name) : undefined
  const sequence = selected?.kind === 'sequence' ? sequences.find((x) => x.name === selected.name) : undefined
  const s = result.diff.summary
  const includedCount = changed.filter((n) => included.has(n)).length
  const statementCount = statementsForObjects(result.statements ?? [], objects, result.targetSchema).length

  const setIncluded = (next: Set<string>) => setObjects(changed.every((n) => next.has(n)) ? null : changed.filter((n) => next.has(n)))
  const toggle = (name: string, on: boolean) => {
    const next = new Set(included)
    if (on) next.add(name)
    else next.delete(name)
    setIncluded(next)
  }

  const item = (kind: Kind, name: string, status: CompareStatus) => {
    const info = risks.get(objectKey(result.targetSchema, name))
    return (
      <div
        key={`${kind}-${name}`}
        className={cn(
          'w-full flex items-center gap-1.5 px-2 py-1 text-left text-xs hover:bg-surface-raised',
          selected?.kind === kind && selected.name === name && 'bg-primary/10',
        )}
      >
        {status !== 'identical' ? (
          <Tip label={t('compare.engine.include')}>
            <span className="flex">
              <Checkbox checked={included.has(name)} onCheckedChange={(v) => toggle(name, v === true)} aria-label={t('compare.engine.include')} />
            </span>
          </Tip>
        ) : (
          <span className="w-4 shrink-0" />
        )}
        <button className="flex items-center gap-1.5 flex-1 min-w-0 text-left" onClick={() => setSelected({ kind, name })}>
          {KIND_ICONS[kind]}
          <span className={cn('font-mono truncate flex-1', status !== 'identical' && !included.has(name) && 'text-text-muted line-through')}>{name}</span>
        </button>
        {info && (
          <Tip label={t('compare.engine.statements', { count: info.count })}>
            <span className="text-[9px] text-text-muted tabular-nums">{info.count}</span>
          </Tip>
        )}
        {info?.risk && <RiskBadge level={info.risk} />}
        <StatusBadge status={status} />
      </div>
    )
  }

  const empty = groups.every((g) => g.list.length === 0)
  return (
    <div className="flex flex-col gap-2 h-full min-h-0">
      <div className="flex items-center gap-3 text-[11px] flex-wrap">
        <span className="text-text-muted">{result.sourceSchema} → {result.targetSchema}</span>
        <span className="flex gap-1.5">
          <span className={cn('rounded px-1.5 py-0.5', STATUS_CLASSES.added)}>{s.added} {t('compare.status.added')}</span>
          <span className={cn('rounded px-1.5 py-0.5', STATUS_CLASSES.removed)}>{s.removed} {t('compare.status.removed')}</span>
          <span className={cn('rounded px-1.5 py-0.5', STATUS_CLASSES.modified)}>{s.modified} {t('compare.status.modified')}</span>
          <span className={cn('rounded px-1.5 py-0.5', STATUS_CLASSES.identical)}>{s.identical} {t('compare.status.identical')}</span>
        </span>
        {changed.length > 0 && (
          <span className="flex items-center gap-2 text-text-muted">
            <span>{t('compare.engine.selectedObjects', { selected: includedCount, count: changed.length })}</span>
            <span>·</span>
            <span>{t('compare.engine.statements', { count: statementCount })}</span>
            <button className="text-primary hover:underline" onClick={() => setIncluded(new Set(changed))}>{t('compare.selectAll')}</button>
            <button className="text-primary hover:underline" onClick={() => setIncluded(new Set())}>{t('compare.deselectAll')}</button>
          </span>
        )}
        <label className="ml-auto flex items-center gap-1.5 text-text-muted cursor-pointer">
          <Checkbox checked={hideIdentical} onCheckedChange={(v) => setHideIdentical(v === true)} />
          {t('compare.hideIdentical')}
        </label>
      </div>
      <div className="grid grid-cols-[280px_1fr] gap-2 flex-1 min-h-0">
        <div className="border border-border rounded-md overflow-y-auto">
          {groups.map((g) =>
            g.list.length > 0 ? (
              <div key={g.kind}>
                <div className="px-2 py-1 text-[10px] font-medium uppercase tracking-wide text-text-muted bg-surface sticky top-0">{g.title} ({g.list.length})</div>
                {g.list.map((x) => item(g.kind, x.name, x.status))}
              </div>
            ) : null,
          )}
          {empty && <p className="p-3 text-xs text-text-muted">{t('compare.noDifference')}</p>}
        </div>
        <div className="border border-border rounded-md overflow-auto p-2 min-h-0">
          {table ? <TableDetail table={table} /> : view ? <ViewDetail view={view} /> : enumDiff ? (
            <Section title={t('compare.engine.enums')}>
              <DiffRow name={enumDiff.name} status={enumDiff.status} source={enumSql(enumDiff.source)} target={enumSql(enumDiff.target)} />
            </Section>
          ) : sequence ? (
            <Section title={t('compare.engine.sequences')}>
              <DiffRow name={sequence.name} status={sequence.status} source={sequenceSql(sequence.source)} target={sequenceSql(sequence.target)} />
            </Section>
          ) : (
            <p className="text-xs text-text-muted">{t('compare.selectObject')}</p>
          )}
        </div>
      </div>
    </div>
  )
}
