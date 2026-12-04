import { useMemo, useState, type ReactNode } from 'react'
import {
  ArrowDownWideNarrow,
  ArrowUpNarrowWide,
  Calendar,
  CaseSensitive,
  ChevronDown,
  Columns3,
  Database,
  Eye,
  Filter as FilterIcon,
  Hash,
  Link2,
  ListOrdered,
  Plus,
  Search,
  Sigma,
  SquareFunction,
  Table2,
  ToggleLeft,
  X,
} from 'lucide-react'
import { isViewType, type SchemaTable } from '@/api/connections'
import { useI18n, type TranslationKey } from '@/i18n'
import { cn, uuid } from '@/lib/utils'
import { Button } from '@/components/ui/button'
import { Checkbox } from '@/components/ui/checkbox'
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover'
import { JoinGlyph } from './JoinGlyph'
import {
  addJoin,
  isSummarized,
  pruneSorts,
  removeGroupBy,
  removeMeasure,
  removeTable,
  suggestCondition,
  tableLabel,
  withSource,
  type JoinCondition,
  type NbJoin,
  type NbMeasure,
  type Notebook,
} from './notebook'
import {
  OPERATORS,
  operatorArity,
  shortTableName,
  type Aggregate,
  type JoinType,
  type Operator,
  type QbCondition,
  type QbTable,
} from './sql-builder'
import { Select } from '@/components/ui/select'
import { Tip } from '@/components/ui/tooltip'

// ── Look ─────────────────────────────────────────

const TONES = {
  data: 'bg-indigo-500/15 text-indigo-300 [[data-theme=light]_&]:bg-indigo-50 [[data-theme=light]_&]:text-indigo-700',
  filter: 'bg-violet-500/15 text-violet-300 [[data-theme=light]_&]:bg-violet-50 [[data-theme=light]_&]:text-violet-700',
  summarize: 'bg-emerald-500/15 text-emerald-300 [[data-theme=light]_&]:bg-emerald-50 [[data-theme=light]_&]:text-emerald-700',
  group: 'bg-sky-500/15 text-sky-300 [[data-theme=light]_&]:bg-sky-50 [[data-theme=light]_&]:text-sky-700',
  sort: 'bg-surface-overlay text-foreground',
}
const SELECT = 'h-7 min-w-0 rounded-md border border-border-subtle bg-surface px-1.5 text-xs text-foreground focus:outline-none focus:ring-1 focus:ring-ring'
const INPUT = 'h-7 min-w-0 rounded-md border border-border-subtle bg-surface px-2 text-xs text-foreground placeholder:text-muted-foreground focus:outline-none focus:ring-1 focus:ring-ring'
const MENU_ITEM = 'flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-xs hover:bg-surface-overlay'

const fold = (s: string) => s.normalize('NFD').replace(/\p{M}/gu, '').toLowerCase()

type Kind = 'number' | 'date' | 'boolean' | 'text'
function kindOf(dataType: string | undefined): Kind {
  const d = (dataType ?? '').toLowerCase()
  if (/^(bool|boolean|bit)$/.test(d)) return 'boolean'
  if (/date|time/.test(d)) return 'date'
  if (/int|serial|numeric|decimal|number|float|double|real|money/.test(d)) return 'number'
  return 'text'
}

function KindIcon({ dataType }: { dataType?: string | undefined }) {
  const k = kindOf(dataType)
  const Icon = k === 'number' ? Hash : k === 'date' ? Calendar : k === 'boolean' ? ToggleLeft : CaseSensitive
  return <Icon className="h-3.5 w-3.5 shrink-0 text-muted-foreground" />
}

/** A column offered in the pickers, with the table it comes from. */
export type ColumnOption = { tableId: string; column: string; dataType?: string | undefined; group: string; primaryKey?: boolean }

const AGG_LABEL: Record<Exclude<Aggregate, ''>, TranslationKey> = {
  COUNT: 'qb.agg.count',
  COUNT_DISTINCT: 'qb.agg.countDistinct',
  SUM: 'qb.agg.sum',
  AVG: 'qb.agg.avg',
  MIN: 'qb.agg.min',
  MAX: 'qb.agg.max',
}
const AGG_MENU: Array<{ aggregate: Exclude<Aggregate, ''>; label: TranslationKey; column: 'none' | 'any' | 'number' }> = [
  { aggregate: 'COUNT', label: 'qb.aggMenu.count', column: 'none' },
  { aggregate: 'COUNT_DISTINCT', label: 'qb.aggMenu.countDistinct', column: 'any' },
  { aggregate: 'SUM', label: 'qb.aggMenu.sum', column: 'number' },
  { aggregate: 'AVG', label: 'qb.aggMenu.avg', column: 'number' },
  { aggregate: 'MIN', label: 'qb.aggMenu.min', column: 'any' },
  { aggregate: 'MAX', label: 'qb.aggMenu.max', column: 'any' },
]
const JOIN_LABEL: Record<JoinType, TranslationKey> = { LEFT: 'qb.join.left', INNER: 'qb.join.inner', RIGHT: 'qb.join.right', FULL: 'qb.join.full' }

// ── Building blocks ──────────────────────────────

function Step({ icon: Icon, title, tone, children, aside }: { icon: typeof Database; title: string; tone: string; children: ReactNode; aside?: ReactNode }) {
  return (
    <section className="space-y-1.5">
      <div className="flex items-center gap-2 text-[10px] font-semibold uppercase tracking-wider text-muted-foreground">
        <span className={cn('inline-flex h-5 w-5 items-center justify-center rounded-md', tone)}>
          <Icon className="h-3 w-3" />
        </span>
        <span className="flex-1">{title}</span>
        {aside}
      </div>
      <div className="flex flex-wrap items-center gap-1.5 rounded-xl border border-border-subtle bg-surface-raised/60 p-2">{children}</div>
    </section>
  )
}

function Pill({ children, tone, onClick, onRemove, title }: { children: ReactNode; tone: string; onClick?: () => void; onRemove?: () => void; title?: string }) {
  const { t } = useI18n()
  return (
    <span className={cn('inline-flex h-7 min-w-0 max-w-full items-center gap-1 rounded-lg pl-2.5 pr-1 text-xs font-medium', !onRemove && 'pr-2.5', tone)}>
      <Tip label={title}><button type="button" onClick={onClick} className="min-w-0 truncate text-left">{children}</button></Tip>
      {onRemove && (
        <Tip label={t('qb.remove')}><button
          type="button"
          onClick={(e) => { e.stopPropagation(); onRemove() }}
          className="shrink-0 rounded p-0.5 opacity-60 hover:bg-foreground/10 hover:opacity-100"
          aria-label={t('qb.remove')}
        >
          <X className="h-3 w-3" />
        </button></Tip>
      )}
    </span>
  )
}

/** A pill opening an editor. */
function PillPopover({ open, onOpenChange, pill, children, className }: { open: boolean; onOpenChange: (o: boolean) => void; pill: ReactNode; children: ReactNode; className?: string }) {
  return (
    <Popover open={open} onOpenChange={onOpenChange}>
      <PopoverTrigger asChild>
        <span className="flex min-w-0 max-w-full">{pill}</span>
      </PopoverTrigger>
      <PopoverContent align="start" className={cn('w-auto p-0', className)}>{children}</PopoverContent>
    </Popover>
  )
}

function AddButton({ label, open, onOpenChange, children, disabled }: { label: string; open: boolean; onOpenChange: (o: boolean) => void; children: ReactNode; disabled?: boolean }) {
  return (
    <Popover open={open} onOpenChange={onOpenChange}>
      <PopoverTrigger asChild>
        <button
          type="button"
          disabled={disabled}
          className="inline-flex h-7 items-center gap-1 rounded-lg border border-dashed border-border px-2.5 text-xs text-muted-foreground hover:border-primary hover:text-primary disabled:pointer-events-none disabled:opacity-40"
        >
          <Plus className="h-3 w-3" />
          {label}
        </button>
      </PopoverTrigger>
      <PopoverContent align="start" className="w-auto p-0">{children}</PopoverContent>
    </Popover>
  )
}

function SearchBox({ value, onChange, placeholder }: { value: string; onChange: (v: string) => void; placeholder: string }) {
  return (
    <div className="relative">
      <Search className="pointer-events-none absolute left-2.5 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-muted-foreground" />
      <input autoFocus value={value} onChange={(e) => onChange(e.target.value)} placeholder={placeholder} className={cn(INPUT, 'h-8 w-full pl-8')} />
    </div>
  )
}

function TableList({ tables, onPick }: { tables: SchemaTable[]; onPick: (name: string) => void }) {
  const { t } = useI18n()
  const [q, setQ] = useState('')
  const listed = q ? tables.filter((tb) => fold(tb.name).includes(fold(q))) : tables
  return (
    <div className="flex max-h-[420px] w-72 flex-col">
      <div className="p-2"><SearchBox value={q} onChange={setQ} placeholder={t('common.filterTables')} /></div>
      <div className="overflow-y-auto px-1 pb-2">
        {listed.map((tb) => (
          <Tip key={tb.name} label={tb.comment ?? tb.name}><button type="button" onClick={() => onPick(tb.name)} className={MENU_ITEM}>
            {isViewType(tb.type) ? <Eye className="h-3.5 w-3.5 shrink-0 text-blue-400" /> : <Table2 className="h-3.5 w-3.5 shrink-0 text-primary/80" />}
            <span className="flex-1 truncate font-mono">{tb.name}</span>
            <span className="text-[10px] text-muted-foreground">{tb.columns.length}</span>
          </button></Tip>
        ))}
        {listed.length === 0 && <p className="px-3 py-4 text-center text-xs text-muted-foreground">{t('common.noTableFound')}</p>}
      </div>
    </div>
  )
}

/** Columns grouped by table — those of the joined tables after the source's. */
function ColumnList({ options, onPick, filter }: { options: ColumnOption[]; onPick: (o: ColumnOption) => void; filter?: ((o: ColumnOption) => boolean) | undefined }) {
  const { t } = useI18n()
  const [q, setQ] = useState('')
  const groups = useMemo(() => {
    const out = new Map<string, ColumnOption[]>()
    for (const o of options) {
      if (filter && !filter(o)) continue
      if (q && !fold(`${o.column} ${o.group}`).includes(fold(q))) continue
      out.set(o.tableId, [...(out.get(o.tableId) ?? []), o])
    }
    return [...out.values()]
  }, [options, q, filter])
  return (
    <div className="flex max-h-[420px] w-72 flex-col">
      <div className="p-2"><SearchBox value={q} onChange={setQ} placeholder={t('qb.searchColumn')} /></div>
      <div className="overflow-y-auto px-1 pb-2">
        {groups.map((list, gi) => (
          <div key={list[0]!.tableId} className="pb-1">
            <div className="flex items-center gap-1.5 px-2 pb-1 pt-2 text-[10px] font-semibold uppercase tracking-wider text-muted-foreground">
              {gi > 0 && <Link2 className="h-3 w-3" />}
              {list[0]!.group}
            </div>
            {list.map((o) => (
              <button key={o.column} type="button" onClick={() => onPick(o)} className={MENU_ITEM}>
                <KindIcon dataType={o.dataType} />
                <span className="flex-1 truncate">{o.column}</span>
                {o.primaryKey && <span className="text-[9px] font-bold text-amber-400">PK</span>}
                <span className="max-w-[90px] truncate text-[10px] text-muted-foreground">{o.dataType}</span>
              </button>
            ))}
          </div>
        ))}
        {groups.length === 0 && <p className="px-3 py-4 text-center text-xs text-muted-foreground">{t('qb.noColumn')}</p>}
      </div>
    </div>
  )
}

// ── Joins ────────────────────────────────────────

function JoinEditor({ schema, nb, initial, onApply, onRemove, driverTypes }: {
  schema: SchemaTable[]
  nb: Notebook
  /** The join edited, or none for a new one. */
  initial?: { join: NbJoin; table: QbTable } | undefined
  driverTypes: JoinType[]
  onApply: (table: string, type: JoinType, conditions: JoinCondition[]) => void
  onRemove?: (() => void) | undefined
}) {
  const { t } = useI18n()
  const [table, setTable] = useState<string | null>(initial?.table.table ?? null)
  const [type, setType] = useState<JoinType>(initial?.join.type ?? 'LEFT')
  const [conditions, setConditions] = useState<JoinCondition[]>(initial?.join.conditions ?? [])
  // The tables a condition may start from: those placed before the joined one.
  const before = initial ? nb.tables.slice(0, nb.tables.findIndex((x) => x.id === initial.table.id)) : nb.tables
  const source = nb.tables[0]
  if (!table || !source) {
    return (
      <TableList
        tables={schema}
        onPick={(name) => {
          setTable(name)
          const suggested = suggestCondition(schema, { ...nb, tables: before }, name)
          setConditions(suggested.length > 0 ? suggested : [{ leftId: source?.id ?? '', leftColumn: '', rightColumn: '' }])
        }}
      />
    )
  }
  const joined = schema.find((x) => x.name === table)
  const rightCols = joined?.columns ?? []
  const ready = conditions.length > 0 && conditions.every((c) => c.leftId && c.leftColumn && c.rightColumn)
  const setCond = (i: number, patch: Partial<JoinCondition>) => setConditions((cs) => cs.map((c, j) => (j === i ? { ...c, ...patch } : c)))
  const leftName = conditions[0] ? tableLabel(before.find((x) => x.id === conditions[0]!.leftId) ?? source) : tableLabel(source)
  const rightName = initial ? tableLabel(initial.table) : shortTableName(table)

  return (
    <div className="w-[24rem] space-y-3 p-3">
      <div className="flex items-center gap-2 rounded-lg bg-surface-overlay/60 p-1.5">
        <span className="flex min-w-0 flex-1 items-center gap-1.5 rounded-md bg-card px-2 py-1.5 text-xs font-semibold">
          <Table2 className="h-3.5 w-3.5 shrink-0 text-muted-foreground" />
          <span className="truncate">{leftName}</span>
        </span>
        <JoinGlyph type={type} className="h-5 w-8 text-primary" />
        {initial ? (
          <span className="flex min-w-0 flex-1 items-center gap-1.5 rounded-md bg-card px-2 py-1.5 text-xs font-semibold">
            <Table2 className="h-3.5 w-3.5 shrink-0 text-muted-foreground" />
            <span className="truncate">{rightName}</span>
          </span>
        ) : (
          <Tip label={t('qb.changeTable')}><button
            type="button"
            onClick={() => setTable(null)}
            className="flex min-w-0 flex-1 items-center gap-1.5 rounded-md bg-card px-2 py-1.5 text-left text-xs font-semibold hover:ring-1 hover:ring-primary/40"
          >
            <Table2 className="h-3.5 w-3.5 shrink-0 text-muted-foreground" />
            <span className="flex-1 truncate">{rightName}</span>
            <ChevronDown className="h-3.5 w-3.5 shrink-0 text-muted-foreground" />
          </button></Tip>
        )}
      </div>

      <div className="space-y-1.5">
        <div className="text-[11px] text-muted-foreground">{t('qb.joinType')}</div>
        <div className="grid grid-cols-4 gap-1.5">
          {(['LEFT', 'INNER', 'RIGHT', 'FULL'] as const).map((k) => {
            const supported = driverTypes.includes(k)
            return (
              <Tip key={k} label={supported ? `${k} JOIN` : t('qb.joinUnsupported')}><button
                type="button"
                aria-pressed={type === k}
                disabled={!supported}
                onClick={() => setType(k)}
                className={cn(
                  'flex flex-col items-center gap-1 rounded-lg border px-1 pb-1.5 pt-2 text-[10px] leading-tight transition-colors disabled:opacity-30',
                  type === k ? 'border-primary bg-primary/10 text-primary' : 'border-border-subtle text-muted-foreground hover:border-foreground/30 hover:text-foreground',
                )}
              >
                <JoinGlyph type={k} className="h-5 w-8" />
                {t(JOIN_LABEL[k])}
              </button></Tip>
            )
          })}
        </div>
        <p className="text-[11px] text-muted-foreground">
          {type === 'INNER'
            ? t('qb.joinHint.inner')
            : type === 'FULL'
              ? t('qb.joinHint.full')
              : t('qb.joinHint.outer', type === 'LEFT' ? { all: leftName, other: rightName } : { all: rightName, other: leftName })}
        </p>
      </div>

      <div className="space-y-1.5">
        <div className="text-[11px] text-muted-foreground">{t('qb.joinOn')}</div>
        {conditions.map((c, i) => (
          <div key={i} className="flex items-center gap-1.5">
            <Select
              className={cn(SELECT, 'flex-1')}
              value={c.leftId && c.leftColumn ? `${c.leftId}|${c.leftColumn}` : ''}
              onValueChange={(v) => {
                const [leftId, ...rest] = v.split('|')
                setCond(i, { leftId: leftId ?? '', leftColumn: rest.join('|') })
              }}
              aria-label={t('qb.joinLeft')}
            >
              <option value="" disabled>{t('qb.joinLeft')}</option>
              {before.map((tb) => (
                <optgroup key={tb.id} label={tableLabel(tb)}>
                  {(schema.find((x) => x.name === tb.table)?.columns ?? []).map((col) => (
                    <option key={col.name} value={`${tb.id}|${col.name}`}>{col.name}</option>
                  ))}
                </optgroup>
              ))}
            </Select>
            <span className="text-xs text-muted-foreground">=</span>
            <Select className={cn(SELECT, 'flex-1')} value={c.rightColumn} onValueChange={(v) => setCond(i, { rightColumn: v })} aria-label={t('qb.joinRight', { table: rightName })}>
              <option value="" disabled>{t('qb.joinRight', { table: rightName })}</option>
              {rightCols.map((col) => <option key={col.name} value={col.name}>{col.name}</option>)}
            </Select>
            {conditions.length > 1 && (
              <button type="button" onClick={() => setConditions((cs) => cs.filter((_, j) => j !== i))} className="rounded p-0.5 text-muted-foreground hover:text-destructive" aria-label={t('qb.remove')}>
                <X className="h-3 w-3" />
              </button>
            )}
          </div>
        ))}
        <button
          type="button"
          onClick={() => setConditions((cs) => [...cs, { leftId: cs[0]?.leftId ?? source.id, leftColumn: '', rightColumn: '' }])}
          className="inline-flex items-center gap-1 text-[11px] text-muted-foreground hover:text-primary"
        >
          <Plus className="h-3 w-3" />
          {t('qb.addJoinCondition')}
        </button>
      </div>

      <div className="flex items-center gap-2">
        {onRemove && <Button size="sm" variant="ghost" className="h-7 text-xs text-destructive" onClick={onRemove}>{t('qb.remove')}</Button>}
        <span className="flex-1" />
        <Button size="sm" className="h-7 text-xs" disabled={!ready} onClick={() => onApply(table, type, conditions)}>
          {initial ? t('qb.apply') : t('qb.join')}
        </Button>
      </div>
    </div>
  )
}

// ── Filters ──────────────────────────────────────

type CondDraft = Pick<QbCondition, 'operator' | 'value' | 'value2'>

/** Edits one condition on a subject (a column, or a measure for the summary filters). */
function ConditionEditor({ subject, dataType, initial, onApply }: { subject: ReactNode; dataType?: string | undefined; initial?: CondDraft | undefined; onApply: (c: CondDraft) => void }) {
  const { t } = useI18n()
  const kind = kindOf(dataType)
  const [operator, setOperator] = useState<Operator>(initial?.operator ?? (kind === 'text' ? 'LIKE' : '='))
  const [value, setValue] = useState(initial?.value ?? '')
  const [value2, setValue2] = useState(initial?.value2 ?? '')
  const arity = operatorArity(operator)
  const ready = arity === 0 || (value.trim() !== '' && (arity === 1 || value2.trim() !== ''))
  const apply = () => ready && onApply({ operator, value: arity ? value : '', value2: arity === 2 ? value2 : '' })
  const inputType = kind === 'number' ? 'number' : kind === 'date' && dataType && !/time/i.test(dataType) ? 'date' : 'text'
  return (
    <form className="w-80 space-y-3 p-3" onSubmit={(e) => { e.preventDefault(); apply() }}>
      <div className="flex items-center gap-2">
        <span className="flex min-w-0 flex-1 items-center gap-1.5 truncate text-xs font-medium">{subject}</span>
        <Select className={cn(SELECT, 'w-32')} value={operator} onValueChange={(v) => setOperator(v as Operator)} aria-label={t('qb.operator')}>
          {OPERATORS.map((op) => <option key={op} value={op}>{op}</option>)}
        </Select>
      </div>
      {arity >= 1 && (
        <div className="flex items-center gap-2">
          <input
            autoFocus
            type={operator.endsWith('IN') ? 'text' : inputType}
            className={cn(INPUT, 'h-8 flex-1')}
            value={value}
            onChange={(e) => setValue(e.target.value)}
            placeholder={operator.endsWith('IN') ? t('qb.listPlaceholder') : operator.endsWith('LIKE') ? '%…%' : t('qb.value')}
            aria-label={t('qb.value')}
          />
          {arity === 2 && (<>
            <span className="text-[11px] text-muted-foreground">{t('qb.and')}</span>
            <input type={inputType} className={cn(INPUT, 'h-8 flex-1')} value={value2} onChange={(e) => setValue2(e.target.value)} aria-label={t('qb.value')} />
          </>)}
        </div>
      )}
      <div className="flex justify-end">
        <Button type="submit" size="sm" className="h-7 text-xs" disabled={!ready}>{initial ? t('qb.update') : t('qb.addFilter')}</Button>
      </div>
    </form>
  )
}

function conditionText(c: CondDraft): string {
  const arity = operatorArity(c.operator)
  if (arity === 0) return c.operator
  if (arity === 2) return `${c.operator} ${c.value} – ${c.value2}`
  return `${c.operator} ${c.operator.endsWith('IN') ? `(${c.value})` : c.value}`
}

// ── Columns ──────────────────────────────────────

function TableColumns({ table, schema, fields, canClear, onChange }: {
  table: QbTable
  schema: SchemaTable | undefined
  fields: string[] | null
  /** False when the other tables show nothing: the result keeps a column. */
  canClear: boolean
  onChange: (fields: string[] | null) => void
}) {
  const { t } = useI18n()
  const [q, setQ] = useState('')
  const all = (schema?.columns ?? []).map((c) => c.name)
  const isOn = (name: string) => fields === null || fields.includes(name)
  const count = fields === null ? all.length : fields.length
  const set = (next: string[]) => {
    if (next.length === 0 && !canClear) return
    onChange(next.length === all.length ? null : all.filter((n) => next.includes(n)))
  }
  const listed = q ? (schema?.columns ?? []).filter((c) => fold(c.name).includes(fold(q))) : (schema?.columns ?? [])
  return (
    <Popover onOpenChange={(o) => { if (!o) setQ('') }}>
      <PopoverTrigger asChild>
        <button type="button" className={cn('inline-flex h-7 max-w-full items-center gap-1.5 rounded-lg pl-2.5 pr-2 text-xs font-medium', TONES.sort)}>
          <Table2 className="h-3.5 w-3.5 shrink-0 text-muted-foreground" />
          <span className="truncate">{tableLabel(table)}</span>
          <span className="shrink-0 font-normal text-muted-foreground">
            {fields === null ? t('qb.allShort') : t('qb.someOf', { count, total: all.length })}
          </span>
          <ChevronDown className="h-3 w-3 shrink-0 opacity-60" />
        </button>
      </PopoverTrigger>
      <PopoverContent align="start" className="w-72 p-0">
        <div className="space-y-2 border-b border-border-subtle p-2">
          <SearchBox value={q} onChange={setQ} placeholder={t('qb.searchColumn')} />
          <div className="flex items-center gap-2 px-1 text-[11px]">
            <span className="flex-1 text-muted-foreground">{t('qb.shownCount', { count })}</span>
            <button type="button" className="font-medium text-primary hover:underline disabled:opacity-40 disabled:no-underline" disabled={fields === null} onClick={() => onChange(null)}>{t('qb.all')}</button>
            <button type="button" className="font-medium text-primary hover:underline disabled:opacity-40 disabled:no-underline" disabled={count === 0 || !canClear} onClick={() => onChange([])}>{t('qb.none')}</button>
          </div>
        </div>
        <div className="max-h-[320px] overflow-y-auto p-1">
          {listed.map((c) => (
            <label key={c.name} className="flex cursor-pointer items-center gap-2 rounded-md px-2 py-1.5 text-xs hover:bg-surface-overlay">
              <Checkbox
                className="h-3.5 w-3.5"
                checked={isOn(c.name)}
                onCheckedChange={(v) => {
                  const current = fields ?? all
                  set(v === true ? [...current, c.name] : current.filter((n) => n !== c.name))
                }}
              />
              <KindIcon dataType={c.dataType} />
              <span className="flex-1 truncate">{c.name}</span>
              <span className="max-w-[90px] truncate text-[10px] text-muted-foreground">{c.dataType}</span>
            </label>
          ))}
        </div>
      </PopoverContent>
    </Popover>
  )
}

// ── Notebook ─────────────────────────────────────

export function QbNotebook({ nb, onChange, schema, joinTypes }: {
  nb: Notebook
  onChange: (nb: Notebook) => void
  schema: SchemaTable[]
  joinTypes: JoinType[]
}) {
  const { t } = useI18n()
  const [open, setOpen] = useState<string | null>(null)
  const [filterColumn, setFilterColumn] = useState<ColumnOption | null>(null)
  const [aggPick, setAggPick] = useState<(typeof AGG_MENU)[number] | null>(null)
  const [havingMeasure, setHavingMeasure] = useState<NbMeasure | null>(null)
  const toggle = (key: string) => (o: boolean) => {
    setOpen(o ? key : null)
    if (!o) { setFilterColumn(null); setAggPick(null); setHavingMeasure(null) }
  }
  const set = (next: Notebook) => onChange(pruneSorts(next))
  const close = () => toggle('')(false)

  const byName = useMemo(() => new Map(schema.map((s) => [s.name, s])), [schema])
  const byId = new Map(nb.tables.map((tb) => [tb.id, tb]))
  const source = nb.tables[0]
  const options: ColumnOption[] = nb.tables.flatMap((tb) => (byName.get(tb.table)?.columns ?? []).map((c) => ({
    tableId: tb.id, column: c.name, dataType: c.dataType, group: tableLabel(tb), primaryKey: c.primaryKey,
  })))
  const colText = (tableId: string, column: string) => (nb.tables.length > 1 || column === '*' ? `${tableLabel(byId.get(tableId) ?? { id: '', table: '?', alias: '' })}.${column}` : column)
  const measureText = (m: Pick<NbMeasure, 'aggregate' | 'tableId' | 'column' | 'alias'>) =>
    m.alias.trim() || (m.aggregate === 'COUNT' && m.column === '*' ? t('qb.agg.rows') : t(AGG_LABEL[m.aggregate], { column: colText(m.tableId, m.column) }))
  const summarized = isSummarized(nb)
  const filters = nb.filters.children.filter((c): c is QbCondition => c.kind === 'cond')
  const having = nb.having.children.filter((c): c is QbCondition => c.kind === 'cond')
  const optionOf = (tableId: string, column: string) => options.find((o) => o.tableId === tableId && o.column === column)

  const setFilters = (children: QbCondition[]) => set({ ...nb, filters: { ...nb.filters, children } })
  const setHaving = (children: QbCondition[]) => set({ ...nb, having: { ...nb.having, children } })
  const combinator = (group: 'filters' | 'having', count: number) => count > 1 && (
    <Tip label={t('qb.combinator')}><button
      type="button"
      onClick={() => set({ ...nb, [group]: { ...nb[group], combinator: nb[group].combinator === 'AND' ? 'OR' : 'AND' } })}
      className="rounded-md px-1.5 py-0.5 normal-case tracking-normal text-muted-foreground hover:bg-surface-overlay hover:text-foreground"
    >
      {nb[group].combinator === 'AND' ? t('qb.matchAll') : t('qb.matchAny')}
    </button></Tip>
  )

  const addMeasure = (aggregate: Exclude<Aggregate, ''>, o?: ColumnOption) => {
    if (!source) return
    set({ ...nb, measures: [...nb.measures, { id: uuid(), aggregate, tableId: o?.tableId ?? source.id, column: o?.column ?? '*', alias: '' }] })
    close()
  }

  // Sorts: the measures and groups once summarized, else any column.
  const sortChoices: Array<{ key: string; label: string; target: Notebook['sorts'][number]['target'] }> = summarized
    ? [
        ...nb.measures.map((m) => ({ key: `m${m.id}`, label: measureText(m), target: { kind: 'measure' as const, id: m.id } })),
        ...nb.groups.map((g) => ({ key: `g${g.id}`, label: colText(g.tableId, g.column), target: { kind: 'column' as const, tableId: g.tableId, column: g.column } })),
      ]
    : []
  const sortLabel = (s: Notebook['sorts'][number]) =>
    s.target.kind === 'measure'
      ? measureText(nb.measures.find((m) => s.target.kind === 'measure' && m.id === s.target.id) ?? { aggregate: 'COUNT', tableId: '', column: '*', alias: '' })
      : colText(s.target.tableId, s.target.column)

  return (
    <div className="space-y-4">
      {/* ── Données ── */}
      <Step icon={Database} title={t('qb.step.data')} tone={TONES.data}>
        <Popover open={open === 'source'} onOpenChange={toggle('source')}>
          <PopoverTrigger asChild>
            {source ? (
              <Tip label={source.table}><button type="button" className={cn('inline-flex h-7 items-center gap-1.5 rounded-lg px-2.5 text-xs font-semibold', TONES.data)}>
                <Table2 className="h-3.5 w-3.5" />
                <span className="font-mono">{source.table}</span>
              </button></Tip>
            ) : (
              <button type="button" className="inline-flex h-7 items-center gap-1 rounded-lg border border-dashed border-primary/60 px-2.5 text-xs text-primary hover:bg-primary/10">
                <Plus className="h-3 w-3" />
                {t('qb.pickTable')}
              </button>
            )}
          </PopoverTrigger>
          <PopoverContent align="start" className="w-auto p-0">
            <TableList tables={schema} onPick={(name) => { onChange(withSource(name, uuid)); close() }} />
          </PopoverContent>
        </Popover>
        {nb.joins.map((j) => {
          const tb = byId.get(j.tableId)
          if (!tb) return null
          const key = `join:${j.tableId}`
          return (
            <PillPopover
              key={j.tableId}
              open={open === key}
              onOpenChange={toggle(key)}
              pill={(
                <Pill tone={TONES.data} onClick={() => setOpen(key)} onRemove={() => set(removeTable(nb, j.tableId))} title={`${j.type} JOIN ${tb.table}`}>
                  <span className="inline-flex items-center gap-1.5">
                    <JoinGlyph type={j.type} className="h-3.5 w-[22px]" />
                    <span className="font-mono">{tableLabel(tb)}</span>
                  </span>
                </Pill>
              )}
            >
              <JoinEditor
                schema={schema}
                nb={nb}
                initial={{ join: j, table: tb }}
                driverTypes={joinTypes}
                onApply={(_table, type, conditions) => { set({ ...nb, joins: nb.joins.map((x) => (x.tableId === j.tableId ? { ...x, type, conditions } : x)) }); close() }}
                onRemove={() => { set(removeTable(nb, j.tableId)); close() }}
              />
            </PillPopover>
          )
        })}
        {source && (
          <AddButton label={t('qb.joinData')} open={open === 'join:new'} onOpenChange={toggle('join:new')}>
            <JoinEditor
              schema={schema}
              nb={nb}
              driverTypes={joinTypes}
              onApply={(table, type, conditions) => { set(addJoin(nb, table, type, conditions, uuid)); close() }}
            />
          </AddButton>
        )}
      </Step>

      {source && (<>
        {/* ── Filtrer ── */}
        <Step icon={FilterIcon} title={t('qb.step.filter')} tone={TONES.filter} aside={combinator('filters', filters.length)}>
          {filters.map((f) => {
            const key = `filter:${f.id}`
            const o = optionOf(f.tableId, f.column)
            return (
              <PillPopover
                key={f.id}
                open={open === key}
                onOpenChange={toggle(key)}
                pill={<Pill tone={TONES.filter} onClick={() => setOpen(key)} onRemove={() => setFilters(filters.filter((x) => x.id !== f.id))}>{`${colText(f.tableId, f.column)} ${conditionText(f)}`}</Pill>}
              >
                <ConditionEditor
                  subject={<><KindIcon dataType={o?.dataType} />{colText(f.tableId, f.column)}</>}
                  dataType={o?.dataType}
                  initial={f}
                  onApply={(c) => { setFilters(filters.map((x) => (x.id === f.id ? { ...x, ...c } : x))); close() }}
                />
              </PillPopover>
            )
          })}
          <AddButton label={t('qb.filter')} open={open === 'filter:new'} onOpenChange={toggle('filter:new')}>
            {filterColumn ? (
              <ConditionEditor
                subject={<><KindIcon dataType={filterColumn.dataType} />{colText(filterColumn.tableId, filterColumn.column)}</>}
                dataType={filterColumn.dataType}
                onApply={(c) => {
                  setFilters([...filters, { kind: 'cond', id: uuid(), tableId: filterColumn.tableId, column: filterColumn.column, aggregate: '', dataType: filterColumn.dataType, ...c }])
                  close()
                }}
              />
            ) : (
              <ColumnList options={options} onPick={setFilterColumn} />
            )}
          </AddButton>
        </Step>

        {/* ── Résumer ── */}
        <Step icon={Sigma} title={t('qb.step.summarize')} tone={TONES.summarize}>
          {nb.measures.map((m) => {
            const key = `measure:${m.id}`
            return (
              <PillPopover
                key={m.id}
                open={open === key}
                onOpenChange={toggle(key)}
                pill={<Pill tone={TONES.summarize} onClick={() => setOpen(key)} onRemove={() => set(removeMeasure(nb, m.id))}>{measureText(m)}</Pill>}
                className="w-72 p-3"
              >
                <form className="space-y-2" onSubmit={(e) => { e.preventDefault(); close() }}>
                  <div className="text-xs font-semibold">{t('qb.measureName')}</div>
                  <input
                    autoFocus
                    className={cn(INPUT, 'h-8 w-full')}
                    value={m.alias}
                    placeholder={measureText({ ...m, alias: '' })}
                    onChange={(e) => set({ ...nb, measures: nb.measures.map((x) => (x.id === m.id ? { ...x, alias: e.target.value.replace(/\s+/g, '_') } : x)) })}
                  />
                  <p className="text-[11px] text-muted-foreground">{t('qb.measureNameHint')}</p>
                </form>
              </PillPopover>
            )
          })}
          <AddButton label={t('qb.measure')} open={open === 'measure:new'} onOpenChange={toggle('measure:new')}>
            {aggPick ? (
              <ColumnList
                options={options}
                filter={aggPick.column === 'number' ? (o) => kindOf(o.dataType) === 'number' : undefined}
                onPick={(o) => addMeasure(aggPick.aggregate, o)}
              />
            ) : (
              <div className="w-56 p-1">
                {AGG_MENU.map((a) => (
                  <button key={a.aggregate} type="button" className={MENU_ITEM} onClick={() => (a.column === 'none' ? addMeasure(a.aggregate) : setAggPick(a))}>
                    <SquareFunction className="h-3.5 w-3.5 text-muted-foreground" />
                    {t(a.label)}
                  </button>
                ))}
              </div>
            )}
          </AddButton>
          <span className="px-1 text-xs text-muted-foreground">{t('qb.by')}</span>
          {nb.groups.map((g) => (
            <Pill key={g.id} tone={TONES.group} onRemove={() => set(removeGroupBy(nb, g.id))}>{colText(g.tableId, g.column)}</Pill>
          ))}
          <AddButton label={t('qb.groupBy')} open={open === 'group:new'} onOpenChange={toggle('group:new')}>
            <ColumnList
              options={options}
              filter={(o) => !nb.groups.some((g) => g.tableId === o.tableId && g.column === o.column)}
              onPick={(o) => { set({ ...nb, groups: [...nb.groups, { id: uuid(), tableId: o.tableId, column: o.column }] }); close() }}
            />
          </AddButton>
        </Step>

        {/* ── Filtrer le résumé ── */}
        {nb.measures.length > 0 && (
          <Step icon={FilterIcon} title={t('qb.step.having')} tone={TONES.filter} aside={combinator('having', having.length)}>
            {having.map((h) => {
              const key = `having:${h.id}`
              const label = measureText({ aggregate: h.aggregate || 'COUNT', tableId: h.tableId, column: h.column, alias: '' })
              return (
                <PillPopover
                  key={h.id}
                  open={open === key}
                  onOpenChange={toggle(key)}
                  pill={<Pill tone={TONES.filter} onClick={() => setOpen(key)} onRemove={() => setHaving(having.filter((x) => x.id !== h.id))}>{`${label} ${conditionText(h)}`}</Pill>}
                >
                  <ConditionEditor
                    subject={<><Sigma className="h-3.5 w-3.5 text-muted-foreground" />{label}</>}
                    dataType={h.aggregate === 'COUNT' || h.aggregate === 'COUNT_DISTINCT' ? 'integer' : h.dataType}
                    initial={h}
                    onApply={(c) => { setHaving(having.map((x) => (x.id === h.id ? { ...x, ...c } : x))); close() }}
                  />
                </PillPopover>
              )
            })}
            <AddButton label={t('qb.filter')} open={open === 'having:new'} onOpenChange={toggle('having:new')}>
              {havingMeasure ? (
                <ConditionEditor
                  subject={<><Sigma className="h-3.5 w-3.5 text-muted-foreground" />{measureText({ ...havingMeasure, alias: '' })}</>}
                  dataType={havingMeasure.aggregate.startsWith('COUNT') ? 'integer' : optionOf(havingMeasure.tableId, havingMeasure.column)?.dataType}
                  onApply={(c) => {
                    const m = havingMeasure
                    setHaving([...having, { kind: 'cond', id: uuid(), tableId: m.tableId, column: m.column, aggregate: m.aggregate, dataType: optionOf(m.tableId, m.column)?.dataType, ...c }])
                    close()
                  }}
                />
              ) : (
                <div className="w-60 p-1">
                  {nb.measures.map((m) => (
                    <button key={m.id} type="button" className={MENU_ITEM} onClick={() => setHavingMeasure(m)}>
                      <Sigma className="h-3.5 w-3.5 text-muted-foreground" />
                      <span className="truncate">{measureText({ ...m, alias: '' })}</span>
                    </button>
                  ))}
                </div>
              )}
            </AddButton>
          </Step>
        )}

        {/* ── Colonnes ── */}
        <Step icon={Columns3} title={t('qb.step.columns')} tone={TONES.sort}>
          {summarized ? (
            <span className="px-1 text-xs text-muted-foreground">{t('qb.summaryDecides')}</span>
          ) : (<>
            {nb.tables.map((tb) => (
              <TableColumns
                key={tb.id}
                table={tb}
                schema={byName.get(tb.table)}
                fields={nb.fields[tb.id] ?? null}
                canClear={nb.tables.some((x) => x.id !== tb.id && (nb.fields[x.id] === null || nb.fields[x.id] === undefined || (nb.fields[x.id]?.length ?? 0) > 0))}
                onChange={(f) => set({ ...nb, fields: { ...nb.fields, [tb.id]: f } })}
              />
            ))}
            <label className="ml-1 inline-flex cursor-pointer items-center gap-1.5 text-xs text-muted-foreground">
              <Checkbox className="h-3.5 w-3.5" checked={nb.distinct} onCheckedChange={(v) => set({ ...nb, distinct: v === true })} />
              {t('qb.distinct')}
            </label>
          </>)}
        </Step>

        {/* ── Trier et limiter ── */}
        <Step icon={ListOrdered} title={t('qb.step.sort')} tone={TONES.sort}>
          {nb.sorts.map((s) => (
            <Pill
              key={s.id}
              tone={TONES.sort}
              title={t('qb.toggleSort')}
              onClick={() => set({ ...nb, sorts: nb.sorts.map((x) => (x.id === s.id ? { ...x, desc: !x.desc } : x)) })}
              onRemove={() => set({ ...nb, sorts: nb.sorts.filter((x) => x.id !== s.id) })}
            >
              <span className="inline-flex items-center gap-1">
                {s.desc ? <ArrowDownWideNarrow className="h-3.5 w-3.5" /> : <ArrowUpNarrowWide className="h-3.5 w-3.5" />}
                {sortLabel(s)}
              </span>
            </Pill>
          ))}
          <AddButton label={t('qb.sort')} open={open === 'sort:new'} onOpenChange={toggle('sort:new')} disabled={summarized && sortChoices.length === 0}>
            {summarized ? (
              <div className="max-h-[360px] w-64 overflow-y-auto p-1">
                {sortChoices.map((c) => (
                  <button key={c.key} type="button" className={MENU_ITEM} onClick={() => { set({ ...nb, sorts: [...nb.sorts, { id: uuid(), target: c.target, desc: c.target.kind === 'measure' }] }); close() }}>
                    <span className="truncate">{c.label}</span>
                  </button>
                ))}
              </div>
            ) : (
              <ColumnList options={options} onPick={(o) => { set({ ...nb, sorts: [...nb.sorts, { id: uuid(), target: { kind: 'column', tableId: o.tableId, column: o.column }, desc: false }] }); close() }} />
            )}
          </AddButton>
          <span className="flex items-center gap-1.5 pl-2 text-xs text-muted-foreground">
            {t('qb.limit')}
            <input
              type="number"
              min={1}
              value={nb.limit ?? ''}
              onChange={(e) => {
                const n = Math.floor(Number(e.target.value))
                set({ ...nb, limit: e.target.value && n > 0 ? n : null })
              }}
              placeholder={t('qb.noLimit')}
              className={cn(INPUT, 'w-24 font-mono')}
              aria-label={t('qb.limit')}
            />
          </span>
        </Step>
      </>)}
    </div>
  )
}
