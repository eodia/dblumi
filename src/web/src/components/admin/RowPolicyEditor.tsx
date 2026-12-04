import { useState } from 'react'
import { useMutation, useQueryClient } from '@tanstack/react-query'
import { Braces, Filter, Pencil, Plus, Trash2, X } from 'lucide-react'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuLabel,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu'
import {
  ROW_OPS,
  permissionsApi,
  permissionsKey,
  type RowCondition,
  type RowOp,
  type RowPolicy,
  type RowValue,
  type Scope,
} from '@/api/permissions'
import { useI18n, type TranslationKey } from '@/i18n'
import { cn } from '@/lib/utils'
import { fail } from './admin-common'
import { Select } from '@/components/ui/select'
import { Tip } from '@/components/ui/tooltip'

const selectClass =
  'h-7 rounded-md border border-input bg-background px-1.5 text-xs focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-ring'

const NO_VALUE: readonly RowOp[] = ['empty', 'not_empty']
const MANY_VALUES: readonly RowOp[] = ['in', 'not_in']

/** `values` holds the chips of in/not in; `value` is the text being typed. */
type Draft = { column: string; op: RowOp; value: string; values: string[] }

const toDraft = (c: RowCondition): Draft =>
  MANY_VALUES.includes(c.op)
    ? { column: c.column, op: c.op, value: '', values: c.values.map(String) }
    : { column: c.column, op: c.op, value: c.values.length ? String(c.values[0]) : '', values: [] }

const emptyDraft = (column: string): Draft => ({ column, op: 'eq', value: '', values: [] })

/** Chips, plus the text still in the input: a value may hold commas. */
const manyValues = (d: Draft) => (d.value.trim() ? [...d.values, d.value.trim()] : d.values)

function toCondition(d: Draft): RowCondition {
  if (NO_VALUE.includes(d.op)) return { column: d.column, op: d.op, values: [] }
  const values = MANY_VALUES.includes(d.op) ? manyValues(d) : [d.value.trim()].filter(Boolean)
  return { column: d.column, op: d.op, values }
}

/** Switching between one and many values keeps what was typed. */
function withOp(d: Draft, op: RowOp): Draft {
  const many = MANY_VALUES.includes(op)
  if (many === MANY_VALUES.includes(d.op)) return { ...d, op }
  return many ? { ...d, op, value: '', values: manyValues({ ...d, values: [] }) } : { ...d, op, value: manyValues(d)[0] ?? '', values: [] }
}

const showValue = (v: RowValue) => (typeof v === 'string' && v.includes(',') ? `"${v}"` : String(v))

const opText = (op: RowOp) => `perm.op.${op}` as TranslationKey

/**
 * The row policy of a group on a table: only the rows matching its conditions
 * are visible. Values may hold `{{user.attribute}}` tokens.
 */
export function RowPolicyEditor({
  scope,
  group,
  columns,
  policy,
  attributes,
  disabled,
}: {
  scope: Scope & { table: string }
  group: string
  columns: string[]
  policy: RowPolicy | undefined
  attributes: string[]
  disabled?: boolean
}) {
  const { t } = useI18n()
  const qc = useQueryClient()
  const [editing, setEditing] = useState(false)
  const [match, setMatch] = useState<'all' | 'any'>('all')
  const [drafts, setDrafts] = useState<Draft[]>([])
  const [description, setDescription] = useState('')

  const start = () => {
    setMatch(policy?.match ?? 'all')
    setDrafts(policy ? policy.conditions.map(toDraft) : [emptyDraft(columns[0] ?? '')])
    setDescription(policy?.description ?? '')
    setEditing(true)
  }

  const save = useMutation({
    mutationFn: () =>
      permissionsApi.setRows({
        ...scope,
        group,
        match,
        conditions: drafts.map(toCondition),
        description: description.trim() || null,
      }),
    onSuccess: () => {
      qc.invalidateQueries({ queryKey: permissionsKey })
      setEditing(false)
    },
    onError: fail,
  })
  const remove = useMutation({
    mutationFn: () => permissionsApi.deleteRows(policy!.id),
    onSuccess: () => {
      qc.invalidateQueries({ queryKey: permissionsKey })
      setEditing(false)
    },
    onError: fail,
  })

  const patch = (i: number, p: Partial<Draft>) => setDrafts((ds) => ds.map((d, j) => (j === i ? { ...d, ...p } : d)))
  const incomplete = drafts.some((d) => !d.column || (!NO_VALUE.includes(d.op) && toCondition(d).values.length === 0))

  if (!editing) {
    return (
      <div className="flex items-start gap-2 rounded-md border border-border-subtle bg-surface px-3 py-2">
        <Filter className="mt-0.5 h-3.5 w-3.5 shrink-0 text-text-muted" />
        <div className="min-w-0 flex-1 text-xs">
          <div className="font-medium">{t('perm.rows.title')}</div>
          {policy ? (
            <div className="mt-0.5 space-y-0.5 text-muted-foreground">
              {policy.description && <div className="italic">{policy.description}</div>}
              <div className="font-mono text-[11px]">
                {policy.conditions
                  .map((c) => `${c.column} ${t(opText(c.op))}${c.values.length ? ` ${c.values.map(showValue).join(', ')}` : ''}`)
                  .join(policy.match === 'all' ? ` ${t('perm.rows.and')} ` : ` ${t('perm.rows.or')} `)}
              </div>
            </div>
          ) : (
            <div className="mt-0.5 text-muted-foreground">{t('perm.rows.none')}</div>
          )}
        </div>
        {!disabled && (
          <Button variant="ghost" size="sm" className="h-6 gap-1 px-2 text-xs" onClick={start}>
            {policy ? <Pencil className="h-3 w-3" /> : <Plus className="h-3 w-3" />}
            {policy ? t('perm.rows.edit') : t('perm.rows.add')}
          </Button>
        )}
      </div>
    )
  }

  return (
    <div className="space-y-2 rounded-md border border-primary/30 bg-surface px-3 py-2">
      <div className="flex flex-wrap items-center gap-2 text-xs">
        <Filter className="h-3.5 w-3.5 text-text-muted" />
        <span className="font-medium">{t('perm.rows.title')}</span>
        <span className="text-muted-foreground">{t('perm.rows.matchPrefix')}</span>
        <div className="inline-flex rounded-md border border-border-subtle p-0.5">
          {(['all', 'any'] as const).map((m) => (
            <button
              key={m}
              type="button"
              onClick={() => setMatch(m)}
              className={cn(
                'rounded px-2 py-0.5 text-[11px]',
                match === m ? 'bg-primary/15 text-primary' : 'text-muted-foreground hover:text-foreground',
              )}
            >
              {m === 'all' ? t('perm.rows.all') : t('perm.rows.any')}
            </button>
          ))}
        </div>
      </div>

      <div className="space-y-1.5">
        {drafts.map((d, i) => (
          <div key={i} className="flex items-center gap-1.5">
            <Select
              className={cn(selectClass, 'w-40')}
              aria-label={t('perm.rows.column')}
              value={d.column}
              onValueChange={(v) => patch(i, { column: v })}
            >
              {!columns.includes(d.column) && <option value={d.column}>{d.column || '—'}</option>}
              {columns.map((c) => (
                <option key={c} value={c}>{c}</option>
              ))}
            </Select>
            <Select
              className={cn(selectClass, 'w-36')}
              aria-label={t('perm.rows.operator')}
              value={d.op}
              onValueChange={(v) => setDrafts((ds) => ds.map((x, j) => (j === i ? withOp(x, v as RowOp) : x)))}
            >
              {ROW_OPS.map((op) => (
                <option key={op} value={op}>{t(opText(op))}</option>
              ))}
            </Select>
            {NO_VALUE.includes(d.op) ? (
              <div className="flex-1" />
            ) : (
              <div className="flex flex-1 items-center gap-1">
                {MANY_VALUES.includes(d.op) ? (
                  <div className="flex min-h-7 flex-1 flex-wrap items-center gap-1 rounded-md border border-input bg-background px-1 py-0.5 focus-within:ring-1 focus-within:ring-ring">
                    {d.values.map((v, k) => (
                      <span key={k} className="inline-flex max-w-full items-center gap-0.5 rounded bg-primary/10 py-0.5 pl-1.5 pr-0.5 font-mono text-[11px] text-foreground">
                        <span className="truncate">{v}</span>
                        <button
                          type="button"
                          aria-label={t('perm.rows.removeValue', { value: v })}
                          className="rounded p-0.5 text-muted-foreground hover:text-destructive"
                          onClick={() => patch(i, { values: d.values.filter((_, m) => m !== k) })}
                        >
                          <X className="h-2.5 w-2.5" />
                        </button>
                      </span>
                    ))}
                    <input
                      value={d.value}
                      onChange={(e) => patch(i, { value: e.target.value })}
                      onKeyDown={(e) => {
                        if (e.key === 'Enter' && d.value.trim()) {
                          e.preventDefault()
                          patch(i, { values: [...d.values, d.value.trim()], value: '' })
                        } else if (e.key === 'Backspace' && !d.value && d.values.length) {
                          patch(i, { values: d.values.slice(0, -1) })
                        }
                      }}
                      onBlur={() => d.value.trim() && patch(i, { values: [...d.values, d.value.trim()], value: '' })}
                      placeholder={d.values.length ? '' : t('perm.rows.values')}
                      aria-label={t('perm.rows.values')}
                      className="h-5 min-w-24 flex-1 bg-transparent px-1 font-mono text-xs outline-none placeholder:text-muted-foreground"
                    />
                  </div>
                ) : (
                  <Input
                    value={d.value}
                    onChange={(e) => patch(i, { value: e.target.value })}
                    placeholder={t('perm.rows.value')}
                    className="h-7 flex-1 font-mono text-xs"
                  />
                )}
                <DropdownMenu>
                  <DropdownMenuTrigger asChild>
                    <Tip label={t('perm.rows.attribute')}><Button variant="ghost" size="sm" className="h-7 w-7 p-0" aria-label={t('perm.rows.attribute')}>
                      <Braces className="h-3.5 w-3.5" />
                    </Button></Tip>
                  </DropdownMenuTrigger>
                  <DropdownMenuContent align="end">
                    <DropdownMenuLabel className="text-[11px] text-muted-foreground">{t('perm.rows.attribute')}</DropdownMenuLabel>
                    {attributes.map((a) => (
                      <DropdownMenuItem
                        key={a}
                        className="font-mono text-xs"
                        onClick={() => {
                          const token = `{{user.${a}}}`
                          patch(i, MANY_VALUES.includes(d.op) ? { values: [...d.values, token] } : { value: token })
                        }}
                      >
                        {`{{user.${a}}}`}
                      </DropdownMenuItem>
                    ))}
                  </DropdownMenuContent>
                </DropdownMenu>
              </div>
            )}
            <Button
              variant="ghost"
              size="sm"
              className="h-7 w-7 p-0 text-muted-foreground hover:text-destructive"
              aria-label={t('perm.rows.removeCondition')}
              disabled={drafts.length === 1}
              onClick={() => setDrafts((ds) => ds.filter((_, j) => j !== i))}
            >
              <X className="h-3.5 w-3.5" />
            </Button>
          </div>
        ))}
        {drafts.length < 50 && (
          <Button
            variant="ghost"
            size="sm"
            className="h-6 gap-1 px-2 text-xs"
            onClick={() => setDrafts((ds) => [...ds, emptyDraft(columns[0] ?? '')])}
          >
            <Plus className="h-3 w-3" />
            {t('perm.rows.addCondition')}
          </Button>
        )}
      </div>

      <Input
        value={description}
        onChange={(e) => setDescription(e.target.value)}
        placeholder={t('perm.rows.description')}
        className="h-7 text-xs"
      />
      <p className="text-[11px] text-text-muted">{t('perm.rows.hint')}</p>

      <div className="flex items-center gap-2">
        {policy && (
          <Button
            variant="ghost"
            size="sm"
            className="h-7 gap-1 text-xs text-destructive hover:text-destructive"
            disabled={remove.isPending}
            onClick={() => remove.mutate()}
          >
            <Trash2 className="h-3 w-3" />
            {t('common.delete')}
          </Button>
        )}
        <div className="flex-1" />
        <Button variant="ghost" size="sm" className="h-7 text-xs" onClick={() => setEditing(false)}>
          {t('common.cancel')}
        </Button>
        <Button size="sm" className="h-7 text-xs" disabled={incomplete || save.isPending} onClick={() => save.mutate()}>
          {t('sheet.save')}
        </Button>
      </div>
    </div>
  )
}
