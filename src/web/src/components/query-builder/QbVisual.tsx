import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import {
  ReactFlow,
  Background,
  BackgroundVariant,
  Controls,
  ConnectionMode,
  useNodesState,
  type Connection,
  type Edge,
  type EdgeTypes,
  type Node,
  type NodeTypes,
  type ReactFlowInstance,
} from '@xyflow/react'
import '@xyflow/react/dist/style.css'
import { Eye, Loader2, Search, Table2 } from 'lucide-react'
import { isViewType, type SchemaTable } from '@/api/connections'
import { useI18n } from '@/i18n'
import { uuid } from '@/lib/utils'
import { useThemeStore } from '@/stores/theme.store'
import { handleColumn } from '@/components/overview/TableNode'
import {
  shortTableName,
  suggestJoins,
  uniqueAlias,
  type JoinType,
  type QbColumn,
  type QbGroup,
  type QbTable,
  type QueryModel,
} from './sql-builder'
import { QbJoinEdge, QbTableNode, type QbEdgeData, type QbNodeData } from './QbCanvas'
import { ColumnsGrid, ConditionGroup, type ColumnOption } from './QbPanels'
import { Tip } from '@/components/ui/tooltip'

const nodeTypes: NodeTypes = { qbTable: QbTableNode }
const edgeTypes: EdgeTypes = { qbJoin: QbJoinEdge }
const DND_TYPE = 'application/x-dblumi-table'

type Tab = 'columns' | 'where' | 'having' | 'options'
type SetModel = (update: (m: QueryModel) => QueryModel) => void

const gridPosition = (n: number) => ({ x: 40 + (n % 4) * 290, y: 30 + Math.floor(n / 4) * 260 + (n % 2) * 30 })

/** The visual builder: tables on a canvas, joins drawn between their columns, and the clause panels below. */
export function QbVisual({ model, setModel, schema, isLoading, joinTypes }: {
  model: QueryModel
  setModel: SetModel
  schema: SchemaTable[]
  isLoading: boolean
  joinTypes: JoinType[]
}) {
  const { t } = useI18n()
  const theme = useThemeStore((s) => s.theme)
  const byName = useMemo(() => new Map(schema.map((tb) => [tb.name, tb])), [schema])
  const [search, setSearch] = useState('')
  const [tab, setTab] = useState<Tab>('columns')
  const [rf, setRf] = useState<ReactFlowInstance<Node<QbNodeData>, Edge> | null>(null)
  const [nodes, setNodes, onNodesChange] = useNodesState<Node<QbNodeData>>([])
  const pendingPos = useRef(new Map<string, { x: number; y: number }>())

  const addTable = useCallback((name: string, position?: { x: number; y: number }) => {
    setModel((m) => {
      const qb: QbTable = { id: uuid(), table: name, alias: uniqueAlias(m.tables, name) }
      const joins = suggestJoins(schema, m.tables, m.joins, qb, uuid)
      pendingPos.current.set(qb.id, position ?? gridPosition(m.tables.length))
      return { ...m, tables: [...m.tables, qb], joins: [...m.joins, ...joins] }
    })
  }, [schema, setModel])

  // ── Model updates ──
  const toggleColumn = useCallback((tableId: string, column: string) => {
    setModel((m) => {
      const existing = m.columns.find((c) => c.tableId === tableId && c.column === column && !c.aggregate)
      if (existing) return { ...m, columns: m.columns.filter((c) => c.id !== existing.id) }
      const col: QbColumn = { id: uuid(), tableId, column, alias: '', aggregate: '', sort: '', sortOrder: 0, output: true }
      return { ...m, columns: [...m.columns, col] }
    })
  }, [setModel])
  const setAlias = useCallback((tableId: string, alias: string) => {
    setModel((m) => ({ ...m, tables: m.tables.map((tb) => (tb.id === tableId ? { ...tb, alias: alias.replace(/\s+/g, '_') } : tb)) }))
  }, [setModel])
  const removeTable = useCallback((tableId: string) => {
    const strip = (g: QbGroup): QbGroup => ({
      ...g,
      children: g.children.filter((c) => c.kind === 'group' || c.tableId !== tableId).map((c) => (c.kind === 'group' ? strip(c) : c)),
    })
    setModel((m) => ({
      ...m,
      tables: m.tables.filter((tb) => tb.id !== tableId),
      joins: m.joins.filter((j) => j.leftId !== tableId && j.rightId !== tableId),
      columns: m.columns.filter((c) => c.tableId !== tableId),
      where: strip(m.where),
      having: strip(m.having),
    }))
  }, [setModel])
  const setJoinType = useCallback((id: string, type: JoinType) => {
    setModel((m) => ({ ...m, joins: m.joins.map((j) => (j.id === id ? { ...j, type } : j)) }))
  }, [setModel])
  const removeJoin = useCallback((id: string) => {
    setModel((m) => ({ ...m, joins: m.joins.filter((j) => j.id !== id) }))
  }, [setModel])

  // ── Canvas ──
  useEffect(() => {
    setNodes((prev) => model.tables.map((qb, i) => {
      const selected = new Set(model.columns.filter((c) => c.tableId === qb.id && !c.aggregate).map((c) => c.column))
      const data: QbNodeData = { qb, schema: byName.get(qb.table), selected, onToggleColumn: toggleColumn, onAlias: setAlias, onRemove: removeTable }
      const old = prev.find((n) => n.id === qb.id)
      if (old) return { ...old, data }
      const position = pendingPos.current.get(qb.id) ?? gridPosition(i)
      pendingPos.current.delete(qb.id)
      return { id: qb.id, type: 'qbTable', position, data }
    }))
  }, [model.tables, model.columns, byName, toggleColumn, setAlias, removeTable, setNodes])

  const edges = useMemo<Edge[]>(() => {
    const pos = new Map(nodes.map((n) => [n.id, n.position.x]))
    return model.joins.map((join) => {
      const leftOfRight = (pos.get(join.leftId) ?? 0) <= (pos.get(join.rightId) ?? 0)
      return {
        id: join.id,
        type: 'qbJoin',
        source: join.leftId,
        target: join.rightId,
        sourceHandle: `c${leftOfRight ? 'r' : 'l'}:${join.leftColumn}`,
        targetHandle: `c${leftOfRight ? 'l' : 'r'}:${join.rightColumn}`,
        data: { join, types: joinTypes, onType: setJoinType, onRemove: removeJoin } satisfies QbEdgeData,
      }
    })
  }, [model.joins, nodes, joinTypes, setJoinType, removeJoin])

  const onConnect = useCallback((c: Connection) => {
    const leftColumn = handleColumn(c.sourceHandle)
    const rightColumn = handleColumn(c.targetHandle)
    if (!leftColumn || !rightColumn || c.source === c.target) return
    setModel((m) => ({ ...m, joins: [...m.joins, { id: uuid(), leftId: c.source, leftColumn, rightId: c.target, rightColumn, type: 'INNER' }] }))
  }, [setModel])

  const onDrop = (e: React.DragEvent) => {
    const name = e.dataTransfer.getData(DND_TYPE)
    if (!name || !rf) return
    e.preventDefault()
    addTable(name, rf.screenToFlowPosition({ x: e.clientX, y: e.clientY }))
  }

  // ── Derived ──
  const options = useMemo<ColumnOption[]>(() => model.tables.flatMap((qb) => {
    const label = qb.alias.trim() || shortTableName(qb.table)
    return (byName.get(qb.table)?.columns ?? []).map((c) => ({ tableId: qb.id, column: c.name, label: `${label}.${c.name}`, dataType: c.dataType }))
  }), [model.tables, byName])

  const filtered = useMemo(() => {
    const q = search.trim().toLowerCase()
    return q ? schema.filter((tb) => tb.name.toLowerCase().includes(q)) : schema
  }, [schema, search])

  const countConds = (g: QbGroup): number => g.children.reduce((n, c) => n + (c.kind === 'group' ? countConds(c) : 1), 0)

  const tabs: Array<{ id: Tab; label: string; count?: number }> = [
    { id: 'columns', label: t('qb.columns'), count: model.columns.length },
    { id: 'where', label: 'WHERE', count: countConds(model.where) },
    { id: 'having', label: 'HAVING', count: countConds(model.having) },
    { id: 'options', label: t('qb.options') },
  ]

  return (
    <div className="flex h-full min-h-0">
      {/* Table list */}
      <aside className="flex w-52 flex-shrink-0 flex-col border-r border-border-subtle">
        <div className="relative p-2">
          <Search className="pointer-events-none absolute left-4 top-1/2 h-3 w-3 -translate-y-1/2 text-muted-foreground" />
          <input
            value={search}
            onChange={(e) => setSearch(e.target.value)}
            placeholder={t('common.filterTables')}
            className="h-7 w-full rounded-md border border-border-subtle bg-surface pl-7 pr-2 text-xs focus:outline-none focus:ring-1 focus:ring-ring"
          />
        </div>
        <div className="min-h-0 flex-1 overflow-auto px-1 pb-2">
          {isLoading && <div className="flex justify-center p-4"><Loader2 className="h-4 w-4 animate-spin text-muted-foreground" /></div>}
          {!isLoading && filtered.length === 0 && <p className="p-3 text-center text-[11px] text-muted-foreground">{t('common.noTableFound')}</p>}
          {filtered.map((tb) => (
            <Tip key={tb.name} label={t('qb.addTableHint')}><button
              type="button"
              draggable
              onDragStart={(e) => { e.dataTransfer.setData(DND_TYPE, tb.name); e.dataTransfer.effectAllowed = 'copy' }}
              onClick={() => addTable(tb.name)}
              className="flex w-full items-center gap-1.5 rounded px-2 py-1 text-left text-[11px] hover:bg-surface-overlay"
            >
              {isViewType(tb.type) ? <Eye className="h-3 w-3 flex-shrink-0 text-violet-400" /> : <Table2 className="h-3 w-3 flex-shrink-0 text-blue-400" />}
              <span className="truncate">{tb.name}</span>
            </button></Tip>
          ))}
        </div>
      </aside>

      {/* Canvas + panels */}
      <div className="flex min-w-0 flex-1 flex-col">
        <div
          className="relative min-h-0 flex-[3] bg-surface"
          onDragOver={(e) => { if (e.dataTransfer.types.includes(DND_TYPE)) { e.preventDefault(); e.dataTransfer.dropEffect = 'copy' } }}
          onDrop={onDrop}
        >
          <ReactFlow
            nodes={nodes}
            edges={edges}
            onNodesChange={onNodesChange}
            onConnect={onConnect}
            onInit={setRf}
            nodeTypes={nodeTypes}
            edgeTypes={edgeTypes}
            colorMode={theme}
            connectionMode={ConnectionMode.Loose}
            deleteKeyCode={null}
            minZoom={0.2}
            maxZoom={2}
            defaultViewport={{ x: 0, y: 0, zoom: 1 }}
            proOptions={{ hideAttribution: true }}
            connectionLineStyle={{ stroke: 'var(--color-primary)', strokeWidth: 1.5 }}
            style={{ background: 'transparent' }}
          >
            <Background variant={BackgroundVariant.Dots} gap={20} size={1} color="var(--color-border-subtle)" />
            <Controls showInteractive={false} className="erd-controls" />
          </ReactFlow>
          {model.tables.length === 0 && (
            <div className="pointer-events-none absolute inset-0 flex items-center justify-center p-6 text-center text-xs text-muted-foreground">
              {t('qb.emptyCanvas')}
            </div>
          )}
        </div>

        <div className="flex min-h-0 flex-[2] flex-col border-t border-border-subtle">
          <div className="flex gap-0.5 border-b border-border-subtle px-2">
            {tabs.map((tb) => (
              <button
                key={tb.id}
                type="button"
                onClick={() => setTab(tb.id)}
                className={`-mb-px border-b-2 px-2.5 py-1.5 text-[11px] font-medium transition-colors ${tab === tb.id ? 'border-primary text-foreground' : 'border-transparent text-muted-foreground hover:text-foreground'}`}
              >
                {tb.label}
                {tb.count ? <span className="ml-1 rounded bg-surface-raised px-1 text-[9px] text-muted-foreground">{tb.count}</span> : null}
              </button>
            ))}
          </div>
          <div className="min-h-0 flex-1 overflow-auto">
            {tab === 'columns' && (
              <ColumnsGrid tables={model.tables} columns={model.columns} options={options} onChange={(columns) => setModel((m) => ({ ...m, columns }))} />
            )}
            {tab === 'where' && (
              <div className="p-3">
                <ConditionGroup group={model.where} options={options} having={false} onChange={(where) => setModel((m) => ({ ...m, where }))} />
              </div>
            )}
            {tab === 'having' && (
              <div className="space-y-2 p-3">
                <p className="text-[11px] text-muted-foreground">{t('qb.havingHint')}</p>
                <ConditionGroup group={model.having} options={options} having onChange={(having) => setModel((m) => ({ ...m, having }))} />
              </div>
            )}
            {tab === 'options' && (
              <div className="space-y-3 p-3 text-xs">
                <label className="flex items-center gap-2">
                  <input type="checkbox" className="h-3.5 w-3.5 accent-primary" checked={model.distinct} onChange={(e) => setModel((m) => ({ ...m, distinct: e.target.checked }))} />
                  DISTINCT
                  <span className="text-[11px] text-muted-foreground">{t('qb.distinctHint')}</span>
                </label>
                <label className="flex items-center gap-2">
                  <span className="w-16">{t('qb.limit')}</span>
                  <input
                    type="number"
                    min={1}
                    value={model.limit ?? ''}
                    onChange={(e) => {
                      const n = Math.floor(Number(e.target.value))
                      setModel((m) => ({ ...m, limit: e.target.value && n > 0 ? n : null }))
                    }}
                    placeholder={t('qb.noLimit')}
                    className="h-7 w-28 rounded-md border border-border-subtle bg-surface px-2 font-mono text-[11px] focus:outline-none focus:ring-1 focus:ring-ring"
                  />
                </label>
                <p className="text-[11px] text-muted-foreground">{t('qb.groupByHint')}</p>
              </div>
            )}
          </div>
        </div>
      </div>
    </div>
  )
}