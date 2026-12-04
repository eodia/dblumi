import { activeDatabaseOf } from '@/lib/run-statement'
import { useState, useCallback, useEffect, useMemo } from 'react'
import { useQuery, useQueryClient } from '@tanstack/react-query'
import {
  DndContext,
  closestCenter,
  KeyboardSensor,
  PointerSensor,
  useSensor,
  useSensors,
  type DragEndEvent,
} from '@dnd-kit/core'
import { SortableContext, verticalListSortingStrategy, useSortable, arrayMove } from '@dnd-kit/sortable'
import { CSS } from '@dnd-kit/utilities'
import { GripVertical, Key, Trash2, Plus, Code2, Undo2, ChevronDown, ChevronRight, Loader2, AlertTriangle } from 'lucide-react'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Checkbox } from '@/components/ui/checkbox'
import { Switch } from '@/components/ui/switch'
import { SlideToConfirm } from '@/components/ui/slide-to-confirm'
import { ComboboxChips } from '@/components/ui/combobox-chips'
import { useI18n } from '@/i18n'
import { cn, uuid } from '@/lib/utils'
import { readSSE } from '@/api/client'
import { connectionsApi, schemaQuery, type SchemaTable, type TableStructure } from '@/api/connections'
import {
  FK_ACTIONS,
  INDEX_METHODS,
  TRIGGER_TOGGLE,
  columnChanged,
  draftFromStructure,
  foreignKeyChanged,
  generateStructureDdl,
  indexChanged,
  normalizeAction,
  previewDdl,
  triggerTemplate,
  type ColumnDraft,
  type ForeignKeyDraft,
  type IndexDraft,
  type StructureDialect,
  type TableDraft,
  type TableOptions,
  type TriggerDraft,
} from '@/lib/structure-ddl'
import { Select } from '@/components/ui/select'
import { Tip } from '@/components/ui/tooltip'

// ── Type suggestions per dialect ───────────────────
const TYPES: Record<StructureDialect, string[]> = {
  postgresql: [
    'integer', 'bigint', 'smallint', 'serial', 'bigserial', 'text', 'varchar(255)', 'char(1)', 'boolean',
    'date', 'timestamp', 'timestamptz', 'time', 'interval', 'numeric(10,2)', 'real', 'double precision',
    'json', 'jsonb', 'uuid', 'bytea', 'inet', 'cidr', 'macaddr', 'xml', 'money', 'tsvector', 'text[]',
  ],
  mysql: [
    'int', 'tinyint', 'smallint', 'mediumint', 'bigint', 'decimal(10,2)', 'float', 'double', 'varchar(255)',
    'char(1)', 'text', 'mediumtext', 'longtext', 'blob', 'longblob', 'date', 'datetime', 'timestamp', 'time',
    'year', 'boolean', 'json', "enum('a','b')", 'binary(16)', 'varbinary(255)', 'bit(1)',
  ],
  mssql: [
    'int', 'bigint', 'smallint', 'tinyint', 'bit', 'decimal(18,2)', 'numeric(18,2)', 'money', 'float', 'real',
    'nvarchar(255)', 'nvarchar(max)', 'varchar(255)', 'varchar(max)', 'nchar(10)', 'char(10)', 'date',
    'datetime2', 'datetime', 'datetimeoffset', 'time', 'uniqueidentifier', 'varbinary(max)', 'xml',
  ],
  oracle: [
    'NUMBER', 'NUMBER(10)', 'NUMBER(10,2)', 'INTEGER', 'FLOAT', 'BINARY_DOUBLE', 'VARCHAR2(255)',
    'NVARCHAR2(255)', 'CHAR(1)', 'CLOB', 'NCLOB', 'BLOB', 'DATE', 'TIMESTAMP', 'TIMESTAMP WITH TIME ZONE', 'RAW(16)',
  ],
  sqlite: ['INTEGER', 'TEXT', 'REAL', 'NUMERIC', 'BLOB', 'BOOLEAN', 'DATE', 'DATETIME', 'VARCHAR(255)'],
}

const DEFAULT_TYPE: Record<StructureDialect, string> = {
  postgresql: 'text', mysql: 'varchar(255)', mssql: 'nvarchar(255)', oracle: 'VARCHAR2(255)', sqlite: 'TEXT',
}

const MYSQL_ENGINES = ['InnoDB', 'MyISAM', 'MEMORY', 'CSV', 'ARCHIVE', 'BLACKHOLE', 'MERGE', 'FEDERATED', 'NDB']

type TabId = 'columns' | 'indexes' | 'foreignKeys' | 'triggers' | 'options'

type WithId<T> = T & { id: string }
type Col = WithId<ColumnDraft>
type Idx = WithId<IndexDraft>
type Fk = WithId<ForeignKeyDraft>
type Trg = WithId<TriggerDraft> & { timing?: string | undefined; events?: string[] | undefined; level?: string | null | undefined }
type Draft = Omit<TableDraft, 'columns' | 'indexes' | 'foreignKeys' | 'triggers'> & {
  columns: Col[]
  indexes: Idx[]
  foreignKeys: Fk[]
  triggers: Trg[]
}

type Props = {
  table: SchemaTable | null
  connectionId: string
  /** Database the table lives in; defaults to the one browsed on the connection. */
  database?: string | null | undefined
  driver: StructureDialect
  onClose: () => void
}

const inputCls = 'h-7 text-xs font-mono'
const selectCls = 'h-7 rounded-md border border-input bg-background px-1.5 text-xs focus:outline-none focus:ring-1 focus:ring-ring'
const rowState = (isNew: boolean, deleted: boolean, modified: boolean) =>
  deleted ? 'border-l-red-500 opacity-50' : isNew ? 'border-l-green-500' : modified ? 'border-l-orange-400' : 'border-l-transparent'

/** `schema.table` of the explorer → the bare name and its schema. */
function splitTableName(t: SchemaTable): { schema: string | null; name: string } {
  if (t.schema && t.name.startsWith(`${t.schema}.`)) return { schema: t.schema, name: t.name.slice(t.schema.length + 1) }
  return { schema: t.schema ?? null, name: t.name }
}

function withIds(d: TableDraft, s?: TableStructure): Draft {
  return {
    ...d,
    columns: d.columns.map((c) => ({ ...c, id: uuid() })),
    indexes: d.indexes.map((i) => ({ ...i, id: uuid() })),
    foreignKeys: d.foreignKeys.map((f) => ({ ...f, id: uuid() })),
    triggers: d.triggers.map((tr) => {
      const meta = s?.triggers.find((x) => x.name === tr.originalName)
      return { ...tr, id: uuid(), timing: meta?.timing, events: meta?.events, level: meta?.level }
    }),
  }
}

/** Without the structure route: what the schema listing knows. */
function draftFromSchemaTable(d: StructureDialect, table: SchemaTable | null): TableDraft {
  const { schema, name } = table?.name ? splitTableName(table) : { schema: null, name: '' }
  const existing = !!table?.name
  const columns: ColumnDraft[] = (table?.columns ?? []).map((c) => {
    const spec = { name: c.name, dataType: c.dataType, nullable: c.nullable, defaultValue: '', identity: false, comment: '' }
    return { ...spec, originalName: c.name, primaryKey: c.primaryKey, deleted: false, original: { ...spec, primaryKey: c.primaryKey } }
  })
  return {
    originalName: existing ? name : null,
    name,
    schema: d === 'mysql' || d === 'sqlite' ? null : schema,
    comment: table?.comment ?? '',
    originalComment: table?.comment ?? '',
    primaryKeyName: null,
    columns,
    indexes: [],
    foreignKeys: [],
    triggers: [],
    options: {},
    originalOrder: columns.map((c) => c.name),
  }
}

// ── Columns ────────────────────────────────────────

function ColumnRow({ col, driver, sortable, onUpdate, onDelete }: {
  col: Col
  driver: StructureDialect
  sortable: boolean
  onUpdate: (id: string, patch: Partial<ColumnDraft>) => void
  onDelete: (id: string) => void
}) {
  const { t } = useI18n()
  const { attributes, listeners, setNodeRef, transform, transition, isDragging } = useSortable({ id: col.id, disabled: !sortable })
  const style = { transform: CSS.Transform.toString(transform), transition }
  const isNew = col.originalName === null
  const modified = !isNew && columnChanged(col)
  return (
    <div
      ref={setNodeRef}
      style={style}
      className={cn('flex items-center gap-1.5 px-2 py-1 border-b border-border-subtle border-l-2', rowState(isNew, col.deleted, modified), isDragging && 'z-10 bg-surface-raised shadow')}
    >
      <Tip label={t('structure.dragHint')}><button aria-label={t('structure.dragHint')}
        type="button"
        className={cn('w-4 text-text-muted', sortable ? 'cursor-grab' : 'invisible')}
        {...attributes}
        {...listeners}
      >
        <GripVertical className="h-3.5 w-3.5" />
      </button></Tip>
      <Input value={col.name} disabled={col.deleted} onChange={(e) => onUpdate(col.id, { name: e.target.value })} className={cn(inputCls, 'flex-1 min-w-[90px]')} placeholder="column" />
      <Input
        value={col.dataType}
        disabled={col.deleted}
        list={`types-${driver}`}
        onChange={(e) => onUpdate(col.id, { dataType: e.target.value })}
        className={cn(inputCls, 'w-36')}
      />
      <div className="w-10 flex justify-center">
        <Checkbox checked={col.nullable} disabled={col.deleted} onCheckedChange={(v) => onUpdate(col.id, { nullable: v === true })} />
      </div>
      <Input value={col.defaultValue} disabled={col.deleted || col.identity} onChange={(e) => onUpdate(col.id, { defaultValue: e.target.value })} className={cn(inputCls, 'w-28')} placeholder="NULL" />
      <Tip label={t('structure.identity')}><div className="w-8 flex justify-center">
        <Checkbox checked={col.identity} disabled={col.deleted} onCheckedChange={(v) => onUpdate(col.id, { identity: v === true, ...(v === true ? { defaultValue: '' } : {}) })} />
      </div></Tip>
      <div className="w-8 flex justify-center">
        <Checkbox checked={col.primaryKey} disabled={col.deleted} onCheckedChange={(v) => onUpdate(col.id, { primaryKey: v === true, ...(v === true ? { nullable: false } : {}) })} />
      </div>
      {driver !== 'sqlite' && (
        <Input value={col.comment} disabled={col.deleted} onChange={(e) => onUpdate(col.id, { comment: e.target.value })} className={cn(inputCls, 'w-28 font-sans')} placeholder="…" />
      )}
      <Tip label={col.deleted ? t('structure.restore') : t('table.deleteColumn')}><Button aria-label={col.deleted ? t('structure.restore') : t('table.deleteColumn')} variant="ghost" size="icon" className="h-7 w-7 text-text-muted" onClick={() => onDelete(col.id)}>
        {col.deleted ? <Undo2 className="h-3.5 w-3.5" /> : <Trash2 className="h-3.5 w-3.5" />}
      </Button></Tip>
    </div>
  )
}

// ── Indexes ────────────────────────────────────────

function IndexRow({ idx, driver, columns, onUpdate, onDelete }: {
  idx: Idx
  driver: StructureDialect
  columns: string[]
  onUpdate: (id: string, patch: Partial<IndexDraft>) => void
  onDelete: (id: string) => void
}) {
  const { t } = useI18n()
  const isNew = idx.originalName === null
  const modified = !isNew && indexChanged(idx)
  const locked = idx.deleted || !!idx.expression
  const options = useMemo(() => [...new Set([...columns, ...idx.columns])].map((c) => ({ id: c, label: c })), [columns, idx.columns])
  const methods = INDEX_METHODS[driver]
  return (
    <div className={cn('flex flex-col gap-1.5 px-3 py-2 border-b border-border-subtle border-l-2', rowState(isNew, idx.deleted, modified))}>
      <div className="flex items-center gap-2">
        <Input value={idx.name} disabled={locked} onChange={(e) => onUpdate(idx.id, { name: e.target.value })} className={cn(inputCls, 'w-48')} placeholder={t('structure.name')} />
        <div className="flex-1 min-w-0">
          {idx.expression ? (
            <code className="text-xs text-text-muted break-all">{idx.columns.join(', ')}</code>
          ) : (
            <ComboboxChips options={options} selected={idx.columns} onChange={(v) => onUpdate(idx.id, { columns: v })} placeholder={t('structure.indexColumns')} disabled={locked} />
          )}
        </div>
        <Tip label={idx.deleted ? t('structure.restore') : t('structure.remove')}><Button aria-label={idx.deleted ? t('structure.restore') : t('structure.remove')} variant="ghost" size="icon" className="h-7 w-7 text-text-muted" onClick={() => onDelete(idx.id)}>
          {idx.deleted ? <Undo2 className="h-3.5 w-3.5" /> : <Trash2 className="h-3.5 w-3.5" />}
        </Button></Tip>
      </div>
      <div className="flex flex-wrap items-center gap-3 text-xs text-text-muted">
        <label className="flex items-center gap-1.5">
          <Checkbox checked={idx.unique} disabled={locked} onCheckedChange={(v) => onUpdate(idx.id, { unique: v === true })} />
          {t('structure.unique')}
        </label>
        {methods.length > 0 && (
          <label className="flex items-center gap-1.5">
            {t('structure.method')}
            <Select className={selectCls} value={idx.method || methods[0] || ''} disabled={locked} onValueChange={(v) => onUpdate(idx.id, { method: v === methods[0] && !idx.original?.method ? '' : v })}>
              {[...new Set([...methods, ...(idx.method ? [idx.method] : [])])].map((m) => <option key={m} value={m}>{m}</option>)}
            </Select>
          </label>
        )}
        {driver === 'postgresql' && (
          <label className="flex items-center gap-1.5">
            <Checkbox checked={!!idx.concurrently} onCheckedChange={(v) => onUpdate(idx.id, { concurrently: v === true })} />
            {t('structure.concurrently')}
          </label>
        )}
        {idx.constraint && <span className="rounded bg-surface-raised px-1.5 py-0.5 text-[10px] uppercase">{t('structure.constraint')}</span>}
        {idx.expression && <span className="text-[11px]">{t('structure.expression')}</span>}
      </div>
      {(driver === 'postgresql' || driver === 'mssql' || driver === 'sqlite') && !idx.expression && (
        <div className="flex items-center gap-2">
          <Input value={idx.where} disabled={locked} onChange={(e) => onUpdate(idx.id, { where: e.target.value })} className={cn(inputCls, 'flex-1')} placeholder={t('structure.where')} />
          {driver !== 'sqlite' && (
            <div className="flex-1 min-w-0">
              <ComboboxChips options={options} selected={idx.include} onChange={(v) => onUpdate(idx.id, { include: v })} placeholder={t('structure.include')} disabled={locked} />
            </div>
          )}
        </div>
      )}
    </div>
  )
}

// ── Foreign keys ───────────────────────────────────

type TableEntry = { key: string; schema: string | null; name: string; columns: string[] }

function ForeignKeyRow({ fk, driver, columns, tables, ownSchema, onUpdate, onDelete }: {
  fk: Fk
  driver: StructureDialect
  columns: string[]
  tables: TableEntry[]
  ownSchema: string | null
  onUpdate: (id: string, patch: Partial<ForeignKeyDraft>) => void
  onDelete: (id: string) => void
}) {
  const { t } = useI18n()
  const isNew = fk.originalName === null
  const modified = !isNew && foreignKeyChanged(fk)
  const current = tables.find((e) => e.name === fk.referencedTable && (fk.referencedSchema ? e.schema === fk.referencedSchema : (e.schema ?? null) === ownSchema))
    ?? tables.find((e) => e.name === fk.referencedTable && !fk.referencedSchema)
  const value = current?.key ?? (fk.referencedTable ? `?${fk.referencedTable}` : '')
  const colOptions = useMemo(() => [...new Set([...columns, ...fk.columns])].map((c) => ({ id: c, label: c })), [columns, fk.columns])
  const refOptions = useMemo(() => [...new Set([...(current?.columns ?? []), ...fk.referencedColumns])].map((c) => ({ id: c, label: c })), [current, fk.referencedColumns])
  const actions = FK_ACTIONS[driver]
  const pickAction = (v: string) => [...new Set([...actions, normalizeAction(v)])]
  return (
    <div className={cn('flex flex-col gap-1.5 px-3 py-2 border-b border-border-subtle border-l-2', rowState(isNew, fk.deleted, modified))}>
      <div className="flex items-center gap-2">
        <Input value={fk.name} disabled={fk.deleted} onChange={(e) => onUpdate(fk.id, { name: e.target.value })} className={cn(inputCls, 'w-48')} placeholder={t('structure.name')} />
        <div className="flex-1 min-w-0">
          <ComboboxChips options={colOptions} selected={fk.columns} onChange={(v) => onUpdate(fk.id, { columns: v })} placeholder={t('structure.indexColumns')} disabled={fk.deleted} />
        </div>
        <Tip label={fk.deleted ? t('structure.restore') : t('structure.remove')}><Button aria-label={fk.deleted ? t('structure.restore') : t('structure.remove')} variant="ghost" size="icon" className="h-7 w-7 text-text-muted" onClick={() => onDelete(fk.id)}>
          {fk.deleted ? <Undo2 className="h-3.5 w-3.5" /> : <Trash2 className="h-3.5 w-3.5" />}
        </Button></Tip>
      </div>
      <div className="flex items-center gap-2">
        <span className="text-xs text-text-muted w-4 text-center">→</span>
        <Select
          className={cn(selectCls, 'w-44 font-mono')}
          value={value}
          disabled={fk.deleted}
          title={t('structure.referencedTable')}
          onValueChange={(v) => {
            const entry = tables.find((x) => x.key === v)
            if (!entry) return
            const referencedSchema = entry.schema && entry.schema !== ownSchema ? entry.schema : ''
            onUpdate(fk.id, { referencedSchema, referencedTable: entry.name, referencedColumns: [] })
          }}
        >
          <option value="" disabled>{t('structure.pickTable')}</option>
          {value.startsWith('?') && <option value={value}>{fk.referencedSchema ? `${fk.referencedSchema}.` : ''}{fk.referencedTable}</option>}
          {tables.map((e) => <option key={e.key} value={e.key}>{e.key}</option>)}
        </Select>
        <div className="flex-1 min-w-0">
          <ComboboxChips options={refOptions} selected={fk.referencedColumns} onChange={(v) => onUpdate(fk.id, { referencedColumns: v })} placeholder={t('structure.referencedColumns')} disabled={fk.deleted} />
        </div>
      </div>
      <div className="flex flex-wrap items-center gap-3 pl-6 text-xs text-text-muted">
        <label className="flex items-center gap-1.5">
          {t('structure.onDelete')}
          <Select className={selectCls} value={normalizeAction(fk.onDelete)} disabled={fk.deleted} onValueChange={(v) => onUpdate(fk.id, { onDelete: v })}>
            {pickAction(fk.onDelete).map((a) => <option key={a} value={a}>{a}</option>)}
          </Select>
        </label>
        {driver !== 'oracle' && (
          <label className="flex items-center gap-1.5">
            {t('structure.onUpdate')}
            <Select className={selectCls} value={normalizeAction(fk.onUpdate)} disabled={fk.deleted} onValueChange={(v) => onUpdate(fk.id, { onUpdate: v })}>
              {pickAction(fk.onUpdate).map((a) => <option key={a} value={a}>{a}</option>)}
            </Select>
          </label>
        )}
      </div>
    </div>
  )
}

// ── Triggers ───────────────────────────────────────

function TriggerRow({ trg, driver, onUpdate, onDelete, onResetTemplate }: {
  trg: Trg
  driver: StructureDialect
  onUpdate: (id: string, patch: Partial<Trg>) => void
  onDelete: (id: string) => void
  onResetTemplate: (id: string) => void
}) {
  const { t } = useI18n()
  const isNew = trg.originalName === null
  const [open, setOpen] = useState(isNew)
  const modified = !isNew && (trg.sql.trim() !== trg.originalSql.trim() || trg.enabled !== trg.originalEnabled)
  return (
    <div className={cn('flex flex-col border-b border-border-subtle border-l-2', rowState(isNew, trg.deleted, modified))}>
      <div className="flex items-center gap-2 px-3 py-1.5">
        <Tip label={t('structure.definition')}><button aria-label={t('structure.definition')} type="button" className="text-text-muted" onClick={() => setOpen((v) => !v)}>
          {open ? <ChevronDown className="h-3.5 w-3.5" /> : <ChevronRight className="h-3.5 w-3.5" />}
        </button></Tip>
        {isNew ? (
          <Input value={trg.name} onChange={(e) => onUpdate(trg.id, { name: e.target.value })} className={cn(inputCls, 'w-48')} placeholder={t('structure.name')} />
        ) : (
          <Tip label={trg.name}><span className="font-mono text-xs w-48 truncate">{trg.name}</span></Tip>
        )}
        <span className="flex-1 truncate text-xs text-text-muted">
          {trg.timing ? `${trg.timing} ${(trg.events ?? []).join(' OR ')}${trg.level ? ` · ${trg.level}` : ''}` : ''}
        </span>
        {TRIGGER_TOGGLE[driver] ? (
          <label className="flex items-center gap-1.5 text-xs text-text-muted">
            <Switch className="scale-75" checked={trg.enabled} disabled={trg.deleted} onCheckedChange={(v) => onUpdate(trg.id, { enabled: v })} />
            {trg.enabled ? t('structure.enabled') : t('structure.disabled')}
          </label>
        ) : null}
        <Tip label={trg.deleted ? t('structure.restore') : t('structure.remove')}><Button aria-label={trg.deleted ? t('structure.restore') : t('structure.remove')} variant="ghost" size="icon" className="h-7 w-7 text-text-muted" onClick={() => onDelete(trg.id)}>
          {trg.deleted ? <Undo2 className="h-3.5 w-3.5" /> : <Trash2 className="h-3.5 w-3.5" />}
        </Button></Tip>
      </div>
      {open && (
        <div className="flex flex-col gap-1.5 px-3 pb-2 pl-9">
          <textarea
            value={trg.sql}
            disabled={trg.deleted}
            onChange={(e) => onUpdate(trg.id, { sql: e.target.value })}
            spellCheck={false}
            rows={Math.min(18, Math.max(6, trg.sql.split('\n').length + 1))}
            className="w-full rounded-md border border-input bg-background px-2 py-1.5 font-mono text-xs focus:outline-none focus:ring-1 focus:ring-ring"
          />
          <div className="flex items-center justify-between gap-2 text-[11px] text-text-muted">
            <span>{driver === 'postgresql' ? `${t('structure.triggerHint')} ${t('structure.triggerFunctionHint')}` : t('structure.triggerHint')}</span>
            {isNew && (
              <Button variant="ghost" size="sm" className="h-6 text-[11px]" onClick={() => onResetTemplate(trg.id)}>
                {t('structure.resetTemplate')}
              </Button>
            )}
          </div>
        </div>
      )}
    </div>
  )
}

// ── Editor ─────────────────────────────────────────

export function TableStructureEditor({ table, connectionId, database: databaseProp, driver, onClose }: Props) {
  const database = databaseProp !== undefined ? databaseProp : activeDatabaseOf(connectionId)
  const { t } = useI18n()
  const qc = useQueryClient()
  const existing = !!table?.name
  const target = useMemo(() => (table?.name ? splitTableName(table) : null), [table])

  const structureQuery = useQuery({
    queryKey: ['table-structure', connectionId, database ?? '', target?.schema ?? '', target?.name ?? ''],
    queryFn: () => connectionsApi.tableStructure(connectionId, target!.name, { database, schema: target!.schema }),
    enabled: !!target,
    retry: false,
    staleTime: 0,
    gcTime: 0,
  })
  const schema = useQuery(schemaQuery(connectionId, database))

  const [draft, setDraft] = useState<Draft | null>(() => (existing ? null : withIds(draftFromSchemaTable(driver, null))))
  const [activeTab, setActiveTab] = useState<TabId>('columns')
  const [error, setError] = useState<string | null>(null)
  const [showSql, setShowSql] = useState(true)
  const [applying, setApplying] = useState(false)

  useEffect(() => {
    if (draft || !existing) return
    if (structureQuery.data) {
      const d = draftFromStructure(driver, structureQuery.data.structure, table?.comment ?? '')
      setDraft(withIds(d, structureQuery.data.structure))
    } else if (structureQuery.isError) {
      setDraft(withIds(draftFromSchemaTable(driver, table)))
    }
  }, [draft, existing, structureQuery.data, structureQuery.isError, driver, table])

  const detailed = !existing || !!structureQuery.data

  const patch = useCallback(<K extends 'columns' | 'indexes' | 'foreignKeys' | 'triggers'>(key: K, fn: (items: Draft[K]) => Draft[K]) => {
    setDraft((d) => (d ? { ...d, [key]: fn(d[key]) } : d))
  }, [])

  /** New items go away, existing ones are flagged (and can be restored). */
  const toggleDelete = useCallback(<K extends 'columns' | 'indexes' | 'foreignKeys' | 'triggers'>(key: K, id: string) => {
    patch(key, (items) => (items as Array<{ id: string; originalName: string | null; deleted: boolean }>)
      .flatMap((x) => (x.id !== id ? [x] : x.originalName === null ? [] : [{ ...x, deleted: !x.deleted }])) as Draft[K])
  }, [patch])

  const update = useCallback(<K extends 'columns' | 'indexes' | 'foreignKeys' | 'triggers'>(key: K) =>
    (id: string, p: Partial<Draft[K][number]>) => patch(key, (items) => (items as Array<{ id: string }>).map((x) => (x.id === id ? { ...x, ...p } : x)) as Draft[K]),
  [patch])

  const sensors = useSensors(useSensor(PointerSensor, { activationConstraint: { distance: 5 } }), useSensor(KeyboardSensor))
  const handleDragEnd = useCallback((event: DragEndEvent) => {
    const { active, over } = event
    if (!over || active.id === over.id) return
    patch('columns', (cols) => arrayMove(cols, cols.findIndex((c) => c.id === active.id), cols.findIndex((c) => c.id === over.id)))
  }, [patch])

  const tableName = draft?.name ?? ''
  const ddl = useMemo(() => (draft ? generateStructureDdl(driver, draft) : { statements: [], warnings: [] }), [draft, driver])

  const liveColumns = useMemo(() => (draft?.columns ?? []).filter((c) => !c.deleted && c.name.trim()).map((c) => c.name), [draft])
  const tables = useMemo<TableEntry[]>(() => (schema.data?.tables ?? [])
    .filter((x) => !x.type || x.type === 'table')
    .map((x) => {
      const { schema: s, name } = splitTableName(x)
      return { key: x.name, schema: s, name, columns: x.columns.map((c) => c.name) }
    }), [schema.data])
  // The edited table may be referenced by itself (with its edited columns).
  const fkTables = useMemo(() => tables.map((e) => (draft?.originalName && e.name === draft.originalName && (e.schema ?? null) === (draft.schema ?? e.schema ?? null) ? { ...e, columns: liveColumns } : e)), [tables, draft, liveColumns])

  const applyChanges = useCallback(async () => {
    setError(null)
    setApplying(true)
    let done = 0
    try {
      for (const sql of ddl.statements) {
        const stream = readSSE('/query', { connectionId, database: database ?? undefined, sql, limit: 1, force: true, source: 'action' })
        for await (const event of stream) {
          let message: string | null = null
          if (event.event === '__http') {
            const body = event.data as { status: number; body: Record<string, unknown> }
            message = (body.body?.message ?? body.body?.title ?? 'SQL error') as string
          } else if (event.event === 'error') {
            message = (event.data as { message: string }).message
          }
          if (message !== null) {
            setError(`${message}\n\nSQL: ${sql}${done ? `\n\n${t('structure.partiallyApplied', { n: done })}` : ''}`)
            if (done) void qc.invalidateQueries({ queryKey: ['table-structure', connectionId] })
            return
          }
        }
        done++
      }
      void qc.invalidateQueries({ queryKey: ['table-structure', connectionId] })
      onClose()
    } finally {
      setApplying(false)
    }
  }, [ddl.statements, connectionId, database, onClose, qc, t])

  const addColumn = () => patch('columns', (cols) => [...cols, {
    id: uuid(), originalName: null, name: '', dataType: DEFAULT_TYPE[driver], nullable: true, defaultValue: '', identity: false, comment: '', primaryKey: false, deleted: false,
  }])
  const addIndex = () => patch('indexes', (items) => [...items, {
    id: uuid(), originalName: null, name: `ix_${tableName || 'table'}_${items.length + 1}`, columns: [], unique: false, method: '', where: '', include: [], deleted: false,
  }])
  const addForeignKey = () => patch('foreignKeys', (items) => [...items, {
    id: uuid(), originalName: null, name: `fk_${tableName || 'table'}_${items.length + 1}`, columns: [], referencedSchema: '', referencedTable: '', referencedColumns: [], onDelete: 'NO ACTION', onUpdate: 'NO ACTION', deleted: false,
  }])
  const templateFor = (name: string) => triggerTemplate(driver, tableName || 'table', draft?.schema ?? null, name)
  const addTrigger = () => patch('triggers', (items) => {
    const name = `trg_${tableName || 'table'}_${items.length + 1}`
    const sql = templateFor(name)
    return [...items, { id: uuid(), originalName: null, name, sql, originalSql: '', enabled: true, originalEnabled: true, deleted: false }]
  })
  const updateTrigger = (id: string, p: Partial<Trg>) => patch('triggers', (items) => items.map((x) => {
    if (x.id !== id) return x
    // Renaming a new trigger follows in its untouched template.
    if (p.name !== undefined && x.originalName === null && x.sql === templateFor(x.name)) return { ...x, ...p, sql: templateFor(p.name) }
    return { ...x, ...p }
  }))
  const resetTemplate = (id: string) => patch('triggers', (items) => items.map((x) => (x.id === id ? { ...x, sql: templateFor(x.name) } : x)))
  const setOptions = (p: Partial<TableOptions>) => setDraft((d) => (d ? { ...d, options: { ...d.options, ...p } } : d))

  const tabs: Array<{ id: TabId; label: string; count?: number | undefined; disabled?: boolean }> = [
    { id: 'columns', label: t('table.columns'), count: draft?.columns.filter((c) => !c.deleted).length },
    { id: 'indexes', label: t('table.indexes'), count: draft?.indexes.filter((x) => !x.deleted).length, disabled: !detailed },
    { id: 'foreignKeys', label: t('table.foreignKeys'), count: draft?.foreignKeys.filter((x) => !x.deleted).length, disabled: !detailed },
    { id: 'triggers', label: t('table.triggers'), count: draft?.triggers.filter((x) => !x.deleted).length, disabled: !detailed },
    { id: 'options', label: t('table.options') },
  ]

  if (!draft) {
    return (
      <div className="flex flex-1 items-center justify-center gap-2 text-sm text-text-muted">
        <Loader2 className="h-4 w-4 animate-spin" />
        {t('structure.loading')}
      </div>
    )
  }

  const sortable = driver === 'mysql' || !existing
  const columnIds = draft.columns.map((c) => c.id)
  const hasChanges = ddl.statements.length > 0 || ddl.warnings.length > 0

  return (
    <div className="flex flex-col h-full min-h-0 bg-card">
      <datalist id={`types-${driver}`}>
        {TYPES[driver].map((ty) => <option key={ty} value={ty} />)}
      </datalist>

      {/* ── Header: table name + comment ──────────── */}
      <div className="flex gap-4 px-4 py-3 border-b border-border-subtle">
        <div className="flex flex-col gap-1 flex-shrink-0">
          <label className="text-xs font-medium text-text-muted">{t('table.tableName')}</label>
          <Input
            value={draft.name}
            onChange={(e) => setDraft({ ...draft, name: e.target.value })}
            placeholder="table_name"
            className="h-8 font-mono text-sm w-[220px]"
          />
          {draft.schema && <span className="text-[10px] font-mono text-text-muted">{draft.schema}</span>}
        </div>
        {driver !== 'sqlite' && (
          <div className="flex flex-col gap-1 flex-1">
            <label className="text-xs font-medium text-text-muted">{t('table.comment')}</label>
            <textarea
              value={draft.comment}
              onChange={(e) => setDraft({ ...draft, comment: e.target.value })}
              placeholder="…"
              rows={2}
              className="w-full rounded-md border border-input bg-background px-3 py-1.5 text-sm focus:outline-none focus:ring-1 focus:ring-ring resize-none"
            />
          </div>
        )}
      </div>

      {existing && structureQuery.isError && (
        <div className="mx-4 mt-2 flex items-start gap-2 rounded-md border border-amber-500/30 bg-amber-500/10 px-3 py-2 text-xs text-amber-600 dark:text-amber-400">
          <AlertTriangle className="h-3.5 w-3.5 mt-0.5 flex-shrink-0" />
          {t('structure.loadFailed', { error: structureQuery.error instanceof Error ? structureQuery.error.message : String(structureQuery.error) })}
        </div>
      )}

      {/* ── Tabs ──────────────────────────────────── */}
      <div className="flex items-center gap-0 px-4 border-b border-border-subtle">
        {tabs.map((tab) => (
          <button
            key={tab.id}
            type="button"
            disabled={tab.disabled}
            onClick={() => setActiveTab(tab.id)}
            className={cn(
              'px-3 py-2 text-xs font-medium transition-colors border-b-2 -mb-px disabled:opacity-40 disabled:cursor-not-allowed',
              activeTab === tab.id ? 'border-primary text-foreground' : 'border-transparent text-text-muted hover:text-foreground',
            )}
          >
            {tab.label}
            {tab.count ? <span className="ml-1 text-[10px] text-text-muted">{tab.count}</span> : null}
          </button>
        ))}
      </div>

      {/* ── Tab content ───────────────────────────── */}
      <div className="flex-1 min-h-0 overflow-auto">
        {activeTab === 'columns' && (
          <div className="flex flex-col">
            <div className="flex items-center gap-1.5 px-2 h-7 border-b border-border-subtle bg-surface-raised/50 text-[10px] font-semibold uppercase tracking-wider text-text-muted border-l-2 border-l-transparent">
              <div className="w-4" />
              <div className="flex-1 min-w-[90px]">{t('table.columnName')}</div>
              <div className="w-36">{t('table.columnType')}</div>
              <div className="w-10 text-center">NULL</div>
              <div className="w-28">{t('table.columnDefault')}</div>
              <Tip label={t('structure.identity')}><div className="w-8 text-center">AI</div></Tip>
              <div className="w-8 text-center"><Key className="inline h-3 w-3" /></div>
              {driver !== 'sqlite' && <div className="w-28">{t('structure.columnComment')}</div>}
              <div className="w-7" />
            </div>
            <DndContext sensors={sensors} collisionDetection={closestCenter} onDragEnd={handleDragEnd}>
              <SortableContext items={columnIds} strategy={verticalListSortingStrategy}>
                {draft.columns.map((col) => (
                  <ColumnRow key={col.id} col={col} driver={driver} sortable={sortable} onUpdate={update('columns')} onDelete={(id) => toggleDelete('columns', id)} />
                ))}
              </SortableContext>
            </DndContext>
            <div className="px-2 py-2">
              <Button variant="ghost" size="sm" className="h-7 text-xs gap-1 text-text-muted hover:text-foreground" onClick={addColumn}>
                <Plus className="h-3.5 w-3.5" />
                {t('table.addColumn')}
              </Button>
            </div>
          </div>
        )}

        {activeTab === 'indexes' && (
          <div className="flex flex-col">
            {draft.indexes.length === 0 && <div className="px-4 py-3 text-xs text-text-muted">{t('structure.noIndexes')}</div>}
            {draft.indexes.map((idx) => (
              <IndexRow key={idx.id} idx={idx} driver={driver} columns={liveColumns} onUpdate={update('indexes')} onDelete={(id) => toggleDelete('indexes', id)} />
            ))}
            <div className="px-2 py-2">
              <Button variant="ghost" size="sm" className="h-7 text-xs gap-1 text-text-muted hover:text-foreground" onClick={addIndex}>
                <Plus className="h-3.5 w-3.5" />
                {t('structure.addIndex')}
              </Button>
            </div>
          </div>
        )}

        {activeTab === 'foreignKeys' && (
          <div className="flex flex-col">
            {draft.foreignKeys.length === 0 && <div className="px-4 py-3 text-xs text-text-muted">{t('structure.noForeignKeys')}</div>}
            {draft.foreignKeys.map((fk) => (
              <ForeignKeyRow
                key={fk.id}
                fk={fk}
                driver={driver}
                columns={liveColumns}
                tables={fkTables}
                ownSchema={draft.schema}
                onUpdate={update('foreignKeys')}
                onDelete={(id) => toggleDelete('foreignKeys', id)}
              />
            ))}
            <div className="px-2 py-2">
              <Button variant="ghost" size="sm" className="h-7 text-xs gap-1 text-text-muted hover:text-foreground" onClick={addForeignKey}>
                <Plus className="h-3.5 w-3.5" />
                {t('structure.addForeignKey')}
              </Button>
            </div>
          </div>
        )}

        {activeTab === 'triggers' && (
          <div className="flex flex-col">
            {draft.triggers.length === 0 && <div className="px-4 py-3 text-xs text-text-muted">{t('structure.noTriggers')}</div>}
            {draft.triggers.map((trg) => (
              <TriggerRow key={trg.id} trg={trg} driver={driver} onUpdate={updateTrigger} onDelete={(id) => toggleDelete('triggers', id)} onResetTemplate={resetTemplate} />
            ))}
            <div className="flex items-center justify-between gap-2 px-2 py-2">
              <Button variant="ghost" size="sm" className="h-7 text-xs gap-1 text-text-muted hover:text-foreground" onClick={addTrigger}>
                <Plus className="h-3.5 w-3.5" />
                {t('structure.addTrigger')}
              </Button>
              {!TRIGGER_TOGGLE[driver] && <span className="text-[11px] text-text-muted">{t('structure.noToggle')}</span>}
            </div>
          </div>
        )}

        {activeTab === 'options' && (
          <div className="p-4 space-y-4 max-w-md">
            {driver === 'mysql' ? (
              <>
                <div className="space-y-1.5">
                  <label className="text-xs font-medium text-text-muted">Engine</label>
                  <Select value={draft.options?.engine ?? ''} onValueChange={(v) => setOptions({ engine: v })} className={cn(selectCls, 'h-8 w-full text-sm')}>
                    <option value="">—</option>
                    {MYSQL_ENGINES.map((eng) => <option key={eng} value={eng}>{eng}</option>)}
                  </Select>
                </div>
                <div className="space-y-1.5">
                  <label className="text-xs font-medium text-text-muted">Character set</label>
                  <Input value={draft.options?.charset ?? ''} onChange={(e) => setOptions({ charset: e.target.value })} placeholder="utf8mb4" className="h-8 text-sm" />
                </div>
                <div className="space-y-1.5">
                  <label className="text-xs font-medium text-text-muted">Collation</label>
                  <Input value={draft.options?.collation ?? ''} onChange={(e) => setOptions({ collation: e.target.value })} placeholder="utf8mb4_unicode_ci" className="h-8 text-sm" />
                </div>
                <div className="space-y-1.5">
                  <label className="text-xs font-medium text-text-muted">Auto increment</label>
                  <Input type="number" value={draft.options?.autoIncrement ?? ''} onChange={(e) => setOptions({ autoIncrement: e.target.value })} placeholder="1" className="h-8 text-sm" />
                </div>
              </>
            ) : driver === 'postgresql' ? (
              <>
                <div className="space-y-1.5">
                  <label className="text-xs font-medium text-text-muted">Tablespace</label>
                  <Input value={draft.options?.tablespace ?? ''} onChange={(e) => setOptions({ tablespace: e.target.value })} placeholder="pg_default" className="h-8 text-sm" />
                </div>
                <div className="space-y-1.5">
                  <label className="text-xs font-medium text-text-muted">Fill factor</label>
                  <Input type="number" value={draft.options?.fillFactor ?? ''} onChange={(e) => setOptions({ fillFactor: e.target.value })} placeholder="100" className="h-8 text-sm" />
                </div>
              </>
            ) : (
              <p className="text-xs text-text-muted">{t('structure.noOptions')}</p>
            )}
          </div>
        )}
      </div>

      {/* ── Warnings ──────────────────────────────── */}
      {ddl.warnings.length > 0 && (
        <div className="mx-4 mb-2 rounded-md border border-amber-500/30 bg-amber-500/10 px-3 py-2 text-xs text-amber-600 dark:text-amber-400">
          <div className="mb-1 font-semibold">{t('structure.warnings')}</div>
          <ul className="list-disc pl-4 space-y-0.5">
            {ddl.warnings.map((w, i) => <li key={i}>{w}</li>)}
          </ul>
        </div>
      )}

      {/* ── SQL Preview ───────────────────────────── */}
      {showSql && (
        <div className="mx-4 mb-2 rounded-md border border-border-subtle bg-surface-raised">
          <div className="flex items-center justify-between px-3 py-1.5 border-b border-border-subtle">
            <span className="text-[10px] font-semibold uppercase tracking-wider text-text-muted">SQL</span>
          </div>
          <pre className="px-3 py-2 text-xs font-mono text-foreground whitespace-pre-wrap overflow-auto max-h-56">
            {ddl.statements.length ? previewDdl(ddl.statements) : t('structure.noChanges')}
          </pre>
        </div>
      )}

      {error && (
        <div className="mx-4 mb-2 rounded-md border border-destructive/30 bg-destructive/10 px-3 py-2 text-xs text-destructive whitespace-pre-wrap max-h-40 overflow-auto">
          {error}
        </div>
      )}

      {/* ── Footer ────────────────────────────────── */}
      <div className="flex items-center justify-between gap-3 px-4 py-3 border-t border-border-subtle">
        <div className="flex items-center gap-2">
          <Button variant="ghost" size="sm" onClick={onClose}>
            {t('common.cancel')}
          </Button>
          <Button variant="ghost" size="sm" className={showSql ? 'text-foreground' : 'text-text-muted'} onClick={() => setShowSql((v) => !v)}>
            <Code2 className="h-3.5 w-3.5 mr-1.5" />
            SQL{ddl.statements.length ? ` (${ddl.statements.length})` : ''}
          </Button>
        </div>
        {hasChanges && !draft.name.trim() && <span className="text-xs text-destructive">{t('table.tableNameRequired')}</span>}
        {ddl.statements.length > 0 && draft.name.trim() && (
          <div className="w-64">
            {applying ? (
              <div className="flex items-center justify-center gap-2 text-xs text-text-muted"><Loader2 className="h-3.5 w-3.5 animate-spin" /></div>
            ) : (
              <SlideToConfirm variant="default" label={t('table.slideToApply')} onConfirm={() => { setShowSql(true); void applyChanges() }} />
            )}
          </div>
        )}
      </div>
    </div>
  )
}
