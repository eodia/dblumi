import { ArrowDown, ArrowUp, FolderPlus, Plus, X } from 'lucide-react'
import { useI18n } from '@/i18n'
import { uuid } from '@/lib/utils'
import { Button } from '@/components/ui/button'
import {
  AGGREGATES,
  OPERATORS,
  emptyGroup,
  operatorArity,
  shortTableName,
  type Aggregate,
  type Operator,
  type QbColumn,
  type QbCondition,
  type QbGroup,
  type QbTable,
  type SortDir,
} from './sql-builder'
import { Select } from '@/components/ui/select'
import { Tip } from '@/components/ui/tooltip'

const SELECT = 'h-7 rounded-md border border-border-subtle bg-surface px-1.5 text-[11px] text-foreground focus:outline-none focus:ring-1 focus:ring-ring'
const INPUT = 'h-7 rounded-md border border-border-subtle bg-surface px-2 font-mono text-[11px] text-foreground focus:outline-none focus:ring-1 focus:ring-ring'
const ICON_BTN = 'inline-flex h-6 w-6 items-center justify-center rounded text-muted-foreground hover:bg-surface-overlay hover:text-foreground disabled:opacity-30 disabled:pointer-events-none'

export type ColumnOption = { tableId: string; column: string; label: string; dataType?: string | undefined }

const tableLabel = (t: QbTable) => t.alias.trim() || shortTableName(t.table)
const aggLabel = (a: Aggregate) => (a === '' ? '—' : a === 'COUNT_DISTINCT' ? 'COUNT DISTINCT' : a)

// ── Selected columns grid ────────────────────────

export function ColumnsGrid({ tables, columns, options, onChange }: {
  tables: QbTable[]
  columns: QbColumn[]
  options: ColumnOption[]
  onChange: (columns: QbColumn[]) => void
}) {
  const { t } = useI18n()
  const patch = (id: string, p: Partial<QbColumn>) => onChange(columns.map((c) => (c.id === id ? { ...c, ...p } : c)))
  const move = (i: number, d: -1 | 1) => {
    const next = [...columns]
    const [item] = next.splice(i, 1)
    if (!item) return
    next.splice(i + d, 0, item)
    onChange(next)
  }
  const byTable = new Map(tables.map((tb) => [tb.id, tb]))
  const first = tables[0]

  return (
    <div className="flex h-full flex-col">
      <div className="min-h-0 flex-1 overflow-auto">
        {columns.length === 0 ? (
          <p className="p-4 text-center text-xs text-muted-foreground">{t('qb.noColumns')}</p>
        ) : (
          <table className="w-full text-[11px]">
            <thead className="sticky top-0 z-10 bg-card text-[10px] uppercase tracking-wider text-muted-foreground">
              <tr className="[&>th]:px-1.5 [&>th]:py-1 [&>th]:text-left [&>th]:font-semibold">
                <th className="w-12" />
                <th>{t('qb.column')}</th>
                <th>{t('qb.alias')}</th>
                <th>{t('qb.aggregate')}</th>
                <th>{t('qb.sort')}</th>
                <th className="w-14">{t('qb.sortOrder')}</th>
                <th className="w-12 text-center">{t('qb.output')}</th>
                <th className="w-8" />
              </tr>
            </thead>
            <tbody>
              {columns.map((c, i) => {
                const tb = byTable.get(c.tableId)
                return (
                  <tr key={c.id} className="border-t border-border/30 [&>td]:px-1.5 [&>td]:py-1">
                    <td className="whitespace-nowrap">
                      <button type="button" className={ICON_BTN} disabled={i === 0} onClick={() => move(i, -1)} aria-label={t('qb.moveUp')}><ArrowUp className="h-3 w-3" /></button>
                      <button type="button" className={ICON_BTN} disabled={i === columns.length - 1} onClick={() => move(i, 1)} aria-label={t('qb.moveDown')}><ArrowDown className="h-3 w-3" /></button>
                    </td>
                    <td>
                      <Select
                        className={`${SELECT} w-full min-w-[140px] max-w-[260px]`}
                        value={`${c.tableId}|${c.column}`}
                        onValueChange={(v) => {
                          const [tableId, ...rest] = v.split('|')
                          patch(c.id, { tableId: tableId ?? c.tableId, column: rest.join('|') })
                        }}
                      >
                        {tables.map((tbl) => <option key={`${tbl.id}|*`} value={`${tbl.id}|*`}>{tableLabel(tbl)}.*</option>)}
                        {options.map((o) => <option key={`${o.tableId}|${o.column}`} value={`${o.tableId}|${o.column}`}>{o.label}</option>)}
                        {!tb && <option value={`${c.tableId}|${c.column}`}>{c.column}</option>}
                      </Select>
                    </td>
                    <td><input className={`${INPUT} w-full min-w-[80px]`} value={c.alias} onChange={(e) => patch(c.id, { alias: e.target.value })} aria-label={t('qb.alias')} /></td>
                    <td>
                      <Select className={SELECT} value={c.aggregate} onValueChange={(v) => patch(c.id, { aggregate: v as Aggregate })} aria-label={t('qb.aggregate')}>
                        {AGGREGATES.map((a) => <option key={a} value={a}>{aggLabel(a)}</option>)}
                      </Select>
                    </td>
                    <td>
                      <Select className={SELECT} value={c.sort} onValueChange={(v) => patch(c.id, { sort: v as SortDir })} aria-label={t('qb.sort')}>
                        <option value="">—</option>
                        <option value="ASC">ASC</option>
                        <option value="DESC">DESC</option>
                      </Select>
                    </td>
                    <td>
                      <input
                        type="number"
                        min={1}
                        className={`${INPUT} w-14`}
                        value={c.sort ? c.sortOrder || '' : ''}
                        disabled={!c.sort}
                        onChange={(e) => patch(c.id, { sortOrder: Number(e.target.value) || 0 })}
                        aria-label={t('qb.sortOrder')}
                      />
                    </td>
                    <td className="text-center">
                      <input type="checkbox" className="h-3.5 w-3.5 accent-primary" checked={c.output} onChange={(e) => patch(c.id, { output: e.target.checked })} aria-label={t('qb.output')} />
                    </td>
                    <td>
                      <button type="button" className={`${ICON_BTN} hover:!text-destructive`} onClick={() => onChange(columns.filter((x) => x.id !== c.id))} aria-label={t('common.delete')}><X className="h-3 w-3" /></button>
                    </td>
                  </tr>
                )
              })}
            </tbody>
          </table>
        )}
      </div>
      <div className="flex gap-1 border-t border-border/40 px-2 py-1.5">
        <Button
          variant="ghost"
          size="sm"
          className="h-6 gap-1 text-[11px]"
          disabled={!first}
          onClick={() => {
            const o = options[0]
            if (!first) return
            onChange([...columns, { id: uuid(), tableId: o?.tableId ?? first.id, column: o?.column ?? '*', alias: '', aggregate: '', sort: '', sortOrder: 0, output: true }])
          }}
        >
          <Plus className="h-3 w-3" />
          {t('qb.addColumn')}
        </Button>
        <Button
          variant="ghost"
          size="sm"
          className="h-6 gap-1 text-[11px]"
          disabled={!first}
          onClick={() => first && onChange([...columns, { id: uuid(), tableId: first.id, column: '*', alias: 'count', aggregate: 'COUNT', sort: '', sortOrder: 0, output: true }])}
        >
          <Plus className="h-3 w-3" />
          COUNT(*)
        </Button>
      </div>
    </div>
  )
}

// ── WHERE / HAVING builder ───────────────────────

function newCondition(options: ColumnOption[], having: boolean): QbCondition {
  const o = options[0]
  return {
    kind: 'cond', id: uuid(), tableId: o?.tableId ?? '', column: o?.column ?? '', aggregate: having ? 'COUNT' : '',
    operator: '=', value: '', value2: '', dataType: o?.dataType,
  }
}

function ConditionRow({ cond, options, having, onChange, onRemove }: {
  cond: QbCondition
  options: ColumnOption[]
  having: boolean
  onChange: (c: QbCondition) => void
  onRemove: () => void
}) {
  const { t } = useI18n()
  const arity = operatorArity(cond.operator)
  const key = `${cond.tableId}|${cond.column}`
  const known = options.some((o) => `${o.tableId}|${o.column}` === key)
  return (
    <div className="flex flex-wrap items-center gap-1.5">
      {having && (
        <Select className={SELECT} value={cond.aggregate} onValueChange={(v) => onChange({ ...cond, aggregate: v as Aggregate })} aria-label={t('qb.aggregate')}>
          {AGGREGATES.map((a) => <option key={a} value={a}>{aggLabel(a)}</option>)}
        </Select>
      )}
      <Select
        className={`${SELECT} max-w-[240px]`}
        value={key}
        onValueChange={(v) => {
          const o = options.find((x) => `${x.tableId}|${x.column}` === v)
          if (o) onChange({ ...cond, tableId: o.tableId, column: o.column, dataType: o.dataType })
          else if (having && v.endsWith('|*')) onChange({ ...cond, tableId: v.slice(0, -2), column: '*', dataType: undefined })
        }}
        aria-label={t('qb.column')}
      >
        {having && options.length > 0 && <option value={`${options[0]!.tableId}|*`}>*</option>}
        {!known && !(having && cond.column === '*') && <option value={key}>{cond.column || '—'}</option>}
        {options.map((o) => <option key={`${o.tableId}|${o.column}`} value={`${o.tableId}|${o.column}`}>{o.label}</option>)}
      </Select>
      <Select className={SELECT} value={cond.operator} onValueChange={(v) => onChange({ ...cond, operator: v as Operator })} aria-label={t('qb.operator')}>
        {OPERATORS.map((op) => <option key={op} value={op}>{op}</option>)}
      </Select>
      {arity >= 1 && (
        <input
          className={`${INPUT} w-44`}
          value={cond.value}
          onChange={(e) => onChange({ ...cond, value: e.target.value })}
          placeholder={cond.operator.endsWith('IN') ? t('qb.listPlaceholder') : t('qb.value')}
          aria-label={t('qb.value')}
        />
      )}
      {arity === 2 && (
        <>
          <span className="text-[10px] text-muted-foreground">AND</span>
          <input className={`${INPUT} w-32`} value={cond.value2} onChange={(e) => onChange({ ...cond, value2: e.target.value })} aria-label={t('qb.value')} />
        </>
      )}
      <button type="button" className={`${ICON_BTN} hover:!text-destructive`} onClick={onRemove} aria-label={t('common.delete')}><X className="h-3 w-3" /></button>
    </div>
  )
}

export function ConditionGroup({ group, options, having, depth = 0, onChange, onRemove }: {
  group: QbGroup
  options: ColumnOption[]
  having: boolean
  depth?: number
  onChange: (g: QbGroup) => void
  onRemove?: () => void
}) {
  const { t } = useI18n()
  const setChild = (id: string, child: QbCondition | QbGroup | null) =>
    onChange({ ...group, children: child ? group.children.map((c) => (c.id === id ? child : c)) : group.children.filter((c) => c.id !== id) })

  return (
    <div className={depth > 0 ? 'space-y-1.5 rounded-md border border-border-subtle bg-surface/40 p-2' : 'space-y-1.5'}>
      <div className="flex items-center gap-1.5">
        <Select
          className={`${SELECT} font-semibold`}
          value={group.combinator}
          onValueChange={(v) => onChange({ ...group, combinator: v as 'AND' | 'OR' })}
          aria-label={t('qb.combinator')}
        >
          <option value="AND">{t('qb.matchAll')}</option>
          <option value="OR">{t('qb.matchAny')}</option>
        </Select>
        <Button variant="ghost" size="sm" className="h-6 gap-1 text-[11px]" disabled={options.length === 0} onClick={() => onChange({ ...group, children: [...group.children, newCondition(options, having)] })}>
          <Plus className="h-3 w-3" />
          {t('qb.addCondition')}
        </Button>
        <Button variant="ghost" size="sm" className="h-6 gap-1 text-[11px]" disabled={options.length === 0} onClick={() => onChange({ ...group, children: [...group.children, { ...emptyGroup(uuid(), group.combinator === 'AND' ? 'OR' : 'AND'), children: [newCondition(options, having)] }] })}>
          <FolderPlus className="h-3 w-3" />
          {t('qb.addGroup')}
        </Button>
        {onRemove && (
          <Tip label={t('qb.removeGroup')}><button type="button" className={`${ICON_BTN} ml-auto hover:!text-destructive`} onClick={onRemove} aria-label={t('qb.removeGroup')}><X className="h-3 w-3" /></button></Tip>
        )}
      </div>
      {group.children.length === 0 && depth === 0 && (
        <p className="text-[11px] text-muted-foreground">{having ? t('qb.noHaving') : t('qb.noWhere')}</p>
      )}
      <div className="space-y-1.5 border-l-2 border-primary/20 pl-3">
        {group.children.map((c) =>
          c.kind === 'group' ? (
            <ConditionGroup key={c.id} group={c} options={options} having={having} depth={depth + 1} onChange={(g) => setChild(c.id, g)} onRemove={() => setChild(c.id, null)} />
          ) : (
            <ConditionRow key={c.id} cond={c} options={options} having={having} onChange={(x) => setChild(c.id, x)} onRemove={() => setChild(c.id, null)} />
          ),
        )}
      </div>
    </div>
  )
}
