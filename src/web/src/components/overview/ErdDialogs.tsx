import { useEffect, useState } from 'react'
import { useQueryClient } from '@tanstack/react-query'
import { toast } from 'sonner'
import { AlertTriangle, ArrowLeftRight, Loader2, Plus, Trash2, Key } from 'lucide-react'
import type { DbDriver, SchemaTable } from '@/api/connections'
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Checkbox } from '@/components/ui/checkbox'
import { SlideToConfirm } from '@/components/ui/slide-to-confirm'
import { useI18n, type TranslationKey } from '@/i18n'
import { copyText, uuid } from '@/lib/utils'
import type { GuardrailInfo } from '@/stores/editor.store'
import { useEditorStore } from '@/stores/editor.store'
import { runDdl } from './ddl-runner'
import {
  commonTypes,
  defaultFkName,
  fkActions,
  UnsupportedDdl,
  type ColumnChange,
  type ColumnDef,
  type FkAction,
  type ForeignKeyDef,
  type UnsupportedReason,
} from './erd-ddl'
import { Select } from '@/components/ui/select'
import { Tip } from '@/components/ui/tooltip'

export const SELECT_CLASS = 'h-8 rounded-md border border-border-subtle bg-surface px-2 text-xs text-foreground focus:outline-none focus:ring-1 focus:ring-ring'

const UNSUPPORTED_KEY: Record<UnsupportedReason, TranslationKey> = {
  sqliteAlterColumn: 'erd.unsupported.sqliteAlterColumn',
  sqliteForeignKey: 'erd.unsupported.sqliteForeignKey',
  mssqlDropDefault: 'erd.unsupported.mssqlDropDefault',
}

/** Builds statements, turning an `UnsupportedDdl` into a toast. */
export function tryDdl(t: (k: TranslationKey) => string, build: () => string[]): string[] | null {
  try {
    return build()
  } catch (err) {
    if (err instanceof UnsupportedDdl) toast.error(t(UNSUPPORTED_KEY[err.reason]))
    else toast.error(err instanceof Error ? err.message : String(err))
    return null
  }
}

// ── DDL preview & execution ──────────────────────

export type DdlRequest = { title: string; statements: string[]; destructive: boolean }

export function DdlPreviewDialog({ request, connectionId, database, onClose }: {
  request: DdlRequest | null
  connectionId: string
  database: string | null
  onClose: () => void
}) {
  const { t } = useI18n()
  const qc = useQueryClient()
  const [running, setRunning] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const [held, setHeld] = useState<{ index: number; guardrail: GuardrailInfo } | null>(null)

  useEffect(() => { setError(null); setHeld(null); setRunning(false) }, [request])

  if (!request) return null
  const sql = request.statements.map((s) => `${s};`).join('\n\n')

  const execute = async (start = 0, force = false) => {
    setRunning(true)
    setError(null)
    setHeld(null)
    const outcome = await runDdl(connectionId, database, request.statements, { start, force })
    setRunning(false)
    if (outcome.status === 'guardrail') { setHeld({ index: outcome.index, guardrail: outcome.guardrail }); return }
    // Statements that ran before an error changed the schema too.
    void qc.invalidateQueries({ queryKey: ['schema', connectionId] })
    if (outcome.status === 'error') {
      setError(request.statements.length > 1 ? `${outcome.message}\n\nSQL: ${request.statements[outcome.index]}` : outcome.message)
      return
    }
    toast.success(t('erd.applied'))
    onClose()
  }

  const openInEditor = () => {
    useEditorStore.getState().openQueryOn({ connectionId, database }, sql)
    onClose()
  }

  return (
    <Dialog open onOpenChange={(o) => { if (!o && !running) onClose() }}>
      <DialogContent className="sm:max-w-xl bg-card border-border-subtle">
        <DialogHeader>
          <DialogTitle className="text-base">{request.title}</DialogTitle>
          <DialogDescription className="text-xs">{t('erd.previewHint')}</DialogDescription>
        </DialogHeader>
        <pre className="max-h-72 overflow-auto rounded-md border border-border-subtle bg-surface p-3 font-mono text-[11px] leading-relaxed whitespace-pre-wrap break-words">{sql}</pre>
        {held && (
          <div className="flex gap-2 rounded-md border border-warning/30 bg-warning/10 p-3 text-xs">
            <AlertTriangle className="h-4 w-4 flex-shrink-0 text-warning" />
            <div className="space-y-1">
              <p className="font-medium">{held.guardrail.message}</p>
              {held.guardrail.details && <p className="text-muted-foreground">{held.guardrail.details}</p>}
            </div>
          </div>
        )}
        {error && <pre className="max-h-40 overflow-auto rounded-md border border-destructive/30 bg-destructive/10 p-3 text-[11px] text-destructive whitespace-pre-wrap">{error}</pre>}
        <DialogFooter className="flex-col gap-2 sm:flex-row sm:justify-between">
          <div className="flex gap-1">
            <Button variant="ghost" size="sm" className="h-8 text-xs" onClick={() => void copyText(sql)}>{t('erd.copySql')}</Button>
            <Button variant="ghost" size="sm" className="h-8 text-xs" onClick={openInEditor}>{t('qb.openInEditor')}</Button>
          </div>
          <div className="flex items-center gap-2">
            <Button variant="ghost" size="sm" className="h-8 text-xs" onClick={onClose} disabled={running}>{t('common.cancel')}</Button>
            {held ? (
              <Button
                size="sm"
                variant={held.guardrail.level >= 3 ? 'destructive' : 'default'}
                className="h-8 text-xs"
                disabled={running}
                onClick={() => void execute(held.index, true)}
              >
                {t('erd.confirmRun')}
              </Button>
            ) : request.destructive ? (
              <div className="w-56">
                <SlideToConfirm label={t('erd.slideToRun')} onConfirm={() => void execute()} disabled={running} />
              </div>
            ) : (
              <Button size="sm" className="h-8 text-xs gap-1.5" disabled={running} onClick={() => void execute()}>
                {running && <Loader2 className="h-3.5 w-3.5 animate-spin" />}
                {t('erd.run')}
              </Button>
            )}
          </div>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}

// ── Create table ─────────────────────────────────

type DraftColumn = ColumnDef & { key: string }

const draft = (driver: DbDriver | undefined, patch: Partial<ColumnDef> = {}): DraftColumn => ({
  key: uuid(), name: '', type: commonTypes(driver)[0] ?? '', nullable: true, defaultValue: '', primaryKey: false, ...patch,
})

function TypeInput({ driver, value, onChange, className }: { driver: DbDriver | undefined; value: string; onChange: (v: string) => void; className?: string }) {
  const listId = `erd-types-${driver ?? 'sql'}`
  return (
    <>
      <Input value={value} onChange={(e) => onChange(e.target.value)} list={listId} className={className ?? 'h-8 font-mono text-xs'} placeholder="type" />
      <datalist id={listId}>{commonTypes(driver).map((ty) => <option key={ty} value={ty} />)}</datalist>
    </>
  )
}

export function CreateTableDialog({ open, driver, onClose, onSubmit }: {
  open: boolean
  driver: DbDriver | undefined
  onClose: () => void
  onSubmit: (name: string, columns: ColumnDef[]) => void
}) {
  const { t } = useI18n()
  const [name, setName] = useState('')
  const [cols, setCols] = useState<DraftColumn[]>([])

  useEffect(() => {
    if (!open) return
    setName('')
    setCols([draft(driver, { name: driver === 'oracle' ? 'ID' : 'id', type: commonTypes(driver)[0] ?? 'integer', nullable: false, primaryKey: true })])
  }, [open, driver])

  const patch = (key: string, p: Partial<ColumnDef>) => setCols((cs) => cs.map((c) => (c.key === key ? { ...c, ...p } : c)))
  const valid = name.trim() !== '' && cols.some((c) => c.name.trim() && c.type.trim())

  return (
    <Dialog open={open} onOpenChange={(o) => { if (!o) onClose() }}>
      <DialogContent className="sm:max-w-2xl bg-card border-border-subtle">
        <DialogHeader>
          <DialogTitle className="text-base">{t('erd.newTable')}</DialogTitle>
        </DialogHeader>
        <label className="space-y-1">
          <span className="text-xs font-medium text-muted-foreground">{t('table.tableName')}</span>
          <Input autoFocus value={name} onChange={(e) => setName(e.target.value)} className="h-8 font-mono text-sm" placeholder="table_name" />
        </label>
        <div className="space-y-1">
          <div className="grid grid-cols-[1fr_1fr_1fr_56px_40px_28px] gap-1.5 px-0.5 text-[10px] font-semibold uppercase tracking-wider text-muted-foreground">
            <span>{t('table.columnName')}</span>
            <span>{t('table.columnType')}</span>
            <span>{t('erd.default')}</span>
            <span className="text-center">{t('erd.nullable')}</span>
            <span className="text-center">PK</span>
            <span />
          </div>
          <div className="max-h-72 space-y-1 overflow-auto">
            {cols.map((c) => (
              <div key={c.key} className="grid grid-cols-[1fr_1fr_1fr_56px_40px_28px] items-center gap-1.5">
                <Input value={c.name} onChange={(e) => patch(c.key, { name: e.target.value })} className="h-8 font-mono text-xs" placeholder="column" aria-label={t('table.columnName')} />
                <TypeInput driver={driver} value={c.type} onChange={(v) => patch(c.key, { type: v })} />
                <Input value={c.defaultValue} onChange={(e) => patch(c.key, { defaultValue: e.target.value })} className="h-8 font-mono text-xs" placeholder="—" aria-label={t('erd.default')} />
                <div className="flex justify-center">
                  <Checkbox checked={c.nullable && !c.primaryKey} disabled={c.primaryKey} onCheckedChange={(v) => patch(c.key, { nullable: v === true })} aria-label={t('erd.nullable')} />
                </div>
                <div className="flex justify-center">
                  <Checkbox checked={c.primaryKey} onCheckedChange={(v) => patch(c.key, { primaryKey: v === true })} aria-label="PK" />
                </div>
                <Button variant="ghost" size="sm" className="h-7 w-7 p-0" onClick={() => setCols((cs) => cs.filter((x) => x.key !== c.key))} aria-label={t('common.delete')}>
                  <Trash2 className="h-3.5 w-3.5" />
                </Button>
              </div>
            ))}
          </div>
          <Button variant="ghost" size="sm" className="h-7 gap-1 text-xs" onClick={() => setCols((cs) => [...cs, draft(driver)])}>
            <Plus className="h-3 w-3" />
            {t('erd.addColumn')}
          </Button>
        </div>
        <DialogFooter>
          <Button variant="ghost" size="sm" className="h-8 text-xs" onClick={onClose}>{t('common.cancel')}</Button>
          <Button size="sm" className="h-8 text-xs" disabled={!valid} onClick={() => onSubmit(name.trim(), cols)}>{t('erd.previewSql')}</Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}

// ── Add / edit column ────────────────────────────

export type ColumnDialogState =
  | { mode: 'add'; table: SchemaTable }
  | { mode: 'edit'; table: SchemaTable; column: SchemaTable['columns'][number] }

export function ColumnDialog({ state, driver, onClose, onAdd, onEdit }: {
  state: ColumnDialogState | null
  driver: DbDriver | undefined
  onClose: () => void
  onAdd: (table: SchemaTable, column: ColumnDef) => void
  onEdit: (table: SchemaTable, before: SchemaTable['columns'][number], after: ColumnChange) => void
}) {
  const { t } = useI18n()
  const [name, setName] = useState('')
  const [type, setType] = useState('')
  const [nullable, setNullable] = useState(true)
  const [dflt, setDflt] = useState('')
  const [dropDefault, setDropDefault] = useState(false)

  useEffect(() => {
    if (!state) return
    const c = state.mode === 'edit' ? state.column : null
    setName(c?.name ?? '')
    setType(c?.dataType ?? commonTypes(driver)[0] ?? '')
    setNullable(c?.nullable ?? true)
    setDflt('')
    setDropDefault(false)
  }, [state, driver])

  if (!state) return null
  const valid = name.trim() !== '' && type.trim() !== ''

  const submit = () => {
    if (state.mode === 'add') {
      onAdd(state.table, { name: name.trim(), type: type.trim(), nullable, defaultValue: dflt, primaryKey: false })
    } else {
      const defaultChange: ColumnChange['defaultChange'] = dropDefault ? { kind: 'drop' } : dflt.trim() ? { kind: 'set', value: dflt } : { kind: 'keep' }
      onEdit(state.table, state.column, { name: name.trim(), type: type.trim(), nullable, defaultChange })
    }
  }

  return (
    <Dialog open onOpenChange={(o) => { if (!o) onClose() }}>
      <DialogContent className="sm:max-w-md bg-card border-border-subtle">
        <DialogHeader>
          <DialogTitle className="text-base">
            {state.mode === 'add' ? t('erd.addColumnTo', { table: state.table.name }) : t('erd.editColumn', { column: `${state.table.name}.${state.column.name}` })}
          </DialogTitle>
        </DialogHeader>
        <div className="grid grid-cols-2 gap-3">
          <label className="space-y-1">
            <span className="text-xs font-medium text-muted-foreground">{t('table.columnName')}</span>
            <Input autoFocus value={name} onChange={(e) => setName(e.target.value)} className="h-8 font-mono text-xs" />
          </label>
          <label className="space-y-1">
            <span className="text-xs font-medium text-muted-foreground">{t('table.columnType')}</span>
            <TypeInput driver={driver} value={type} onChange={setType} />
          </label>
          <label className="col-span-2 space-y-1">
            <span className="text-xs font-medium text-muted-foreground">{state.mode === 'edit' ? t('erd.newDefault') : t('erd.default')}</span>
            <Input value={dflt} onChange={(e) => setDflt(e.target.value)} disabled={dropDefault} className="h-8 font-mono text-xs" placeholder={state.mode === 'edit' ? t('erd.keepDefault') : '—'} />
          </label>
          <label className="flex items-center gap-2 text-xs">
            <Checkbox checked={nullable} onCheckedChange={(v) => setNullable(v === true)} />
            {t('erd.nullable')}
          </label>
          {state.mode === 'edit' && (
            <label className="flex items-center gap-2 text-xs">
              <Checkbox checked={dropDefault} onCheckedChange={(v) => setDropDefault(v === true)} />
              {t('erd.dropDefault')}
            </label>
          )}
        </div>
        {state.mode === 'edit' && state.column.primaryKey && (
          <p className="flex items-center gap-1.5 text-[11px] text-muted-foreground"><Key className="h-3 w-3 text-warning" />{t('erd.pkHint')}</p>
        )}
        <DialogFooter>
          <Button variant="ghost" size="sm" className="h-8 text-xs" onClick={onClose}>{t('common.cancel')}</Button>
          <Button size="sm" className="h-8 text-xs" disabled={!valid} onClick={submit}>{t('erd.previewSql')}</Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}

// ── Foreign key ──────────────────────────────────

export type FkDialogState = { source: SchemaTable; target: SchemaTable; sourceColumn: string; targetColumn: string }

export function ForeignKeyDialog({ state: initial, driver, onClose, onSubmit }: {
  state: FkDialogState | null
  driver: DbDriver | undefined
  onClose: () => void
  onSubmit: (fk: ForeignKeyDef) => void
}) {
  const { t } = useI18n()
  const [state, setState] = useState<FkDialogState | null>(null)
  const [pairs, setPairs] = useState<Array<{ from: string; to: string }>>([])
  const [name, setName] = useState('')
  const [onDelete, setOnDelete] = useState<FkAction>('NO ACTION')
  const [onUpdate, setOnUpdate] = useState<FkAction>('NO ACTION')

  const reset = (s: FkDialogState | null) => {
    setState(s)
    if (!s) return
    setPairs([{ from: s.sourceColumn, to: s.targetColumn }])
    setName(defaultFkName(s.source.name, [s.sourceColumn]))
  }

  useEffect(() => {
    reset(initial)
    setOnDelete('NO ACTION')
    setOnUpdate('NO ACTION')
  }, [initial])

  if (!initial || !state) return null
  const swap = () => reset({ source: state.target, target: state.source, sourceColumn: pairs[0]?.to ?? state.targetColumn, targetColumn: pairs[0]?.from ?? state.sourceColumn })
  const deleteActions = fkActions(driver, 'delete')
  const updateActions = fkActions(driver, 'update')
  const valid = name.trim() !== '' && pairs.length > 0 && pairs.every((p) => p.from && p.to)

  return (
    <Dialog open onOpenChange={(o) => { if (!o) onClose() }}>
      <DialogContent className="sm:max-w-lg bg-card border-border-subtle">
        <DialogHeader>
          <DialogTitle className="text-base">{t('erd.newRelation')}</DialogTitle>
          <DialogDescription className="flex items-center gap-2 text-xs">
            <span className="font-mono">{state.source.name} → {state.target.name}</span>
            <Tip label={t('erd.swapDirection')}><Button variant="ghost" size="sm" className="h-6 gap-1 px-1.5 text-[11px]" onClick={swap}>
              <ArrowLeftRight className="h-3 w-3" />
              {t('erd.swapDirection')}
            </Button></Tip>
          </DialogDescription>
          <p className="text-[11px] text-muted-foreground">{t('erd.relationHint')}</p>
        </DialogHeader>
        <label className="space-y-1">
          <span className="text-xs font-medium text-muted-foreground">{t('erd.constraintName')}</span>
          <Input value={name} onChange={(e) => setName(e.target.value)} className="h-8 font-mono text-xs" />
        </label>
        <div className="space-y-1.5">
          <div className="grid grid-cols-[1fr_16px_1fr_28px] gap-1.5 text-[10px] font-semibold uppercase tracking-wider text-muted-foreground">
            <span className="truncate">{state.source.name}</span><span /><span className="truncate">{state.target.name}</span><span />
          </div>
          {pairs.map((p, i) => (
            <div key={i} className="grid grid-cols-[1fr_16px_1fr_28px] items-center gap-1.5">
              <Select className={SELECT_CLASS} value={p.from} onValueChange={(v) => setPairs((ps) => ps.map((x, j) => (j === i ? { ...x, from: v } : x)))} aria-label={state.source.name}>
                <option value="" />
                {state.source.columns.map((c) => <option key={c.name} value={c.name}>{c.name}</option>)}
              </Select>
              <span className="text-center text-xs text-muted-foreground">→</span>
              <Select className={SELECT_CLASS} value={p.to} onValueChange={(v) => setPairs((ps) => ps.map((x, j) => (j === i ? { ...x, to: v } : x)))} aria-label={state.target.name}>
                <option value="" />
                {state.target.columns.map((c) => <option key={c.name} value={c.name}>{c.name}</option>)}
              </Select>
              <Button variant="ghost" size="sm" className="h-7 w-7 p-0" disabled={pairs.length === 1} onClick={() => setPairs((ps) => ps.filter((_, j) => j !== i))} aria-label={t('common.delete')}>
                <Trash2 className="h-3.5 w-3.5" />
              </Button>
            </div>
          ))}
          <Button variant="ghost" size="sm" className="h-7 gap-1 text-xs" onClick={() => setPairs((ps) => [...ps, { from: '', to: '' }])}>
            <Plus className="h-3 w-3" />
            {t('erd.addPair')}
          </Button>
        </div>
        <div className="grid grid-cols-2 gap-3">
          <label className="space-y-1">
            <span className="text-xs font-medium text-muted-foreground">ON DELETE</span>
            <Select className={`${SELECT_CLASS} w-full`} value={onDelete} onValueChange={(v) => setOnDelete(v as FkAction)}>
              {deleteActions.map((a) => <option key={a} value={a}>{a}</option>)}
            </Select>
          </label>
          {updateActions.length > 0 && (
            <label className="space-y-1">
              <span className="text-xs font-medium text-muted-foreground">ON UPDATE</span>
              <Select className={`${SELECT_CLASS} w-full`} value={onUpdate} onValueChange={(v) => setOnUpdate(v as FkAction)}>
                {updateActions.map((a) => <option key={a} value={a}>{a}</option>)}
              </Select>
            </label>
          )}
        </div>
        <DialogFooter>
          <Button variant="ghost" size="sm" className="h-8 text-xs" onClick={onClose}>{t('common.cancel')}</Button>
          <Button
            size="sm"
            className="h-8 text-xs"
            disabled={!valid}
            onClick={() => onSubmit({
              name: name.trim(),
              table: state.source.name,
              columns: pairs.map((p) => p.from),
              refTable: state.target.name,
              refColumns: pairs.map((p) => p.to),
              onDelete,
              onUpdate,
            })}
          >
            {t('erd.previewSql')}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}
