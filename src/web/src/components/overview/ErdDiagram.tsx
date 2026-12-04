// src/web/src/components/overview/ErdDiagram.tsx
import { useMemo, useCallback, useState, useEffect, useRef } from 'react'
import { useQuery } from '@tanstack/react-query'
import { toast } from 'sonner'
import {
  ReactFlow,
  Background,
  Controls,
  MiniMap,
  useNodesState,
  useEdgesState,
  type Node,
  type Edge,
  type NodeTypes,
  type MiniMapNodeProps,
  type Connection,
  type ReactFlowInstance,
  BackgroundVariant,
  ConnectionMode,
  Position,
  MarkerType,
} from '@xyflow/react'
import '@xyflow/react/dist/style.css'
import { Download, LayoutGrid, Pencil, Plus, Workflow } from 'lucide-react'
import { type SchemaTable, schemaQuery } from '@/api/connections'
import { useEditorStore } from '@/stores/editor.store'
import { useI18n } from '@/i18n'
import { Skeleton } from '@/components/ui/skeleton'
import { Button } from '@/components/ui/button'
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuTrigger } from '@/components/ui/dropdown-menu'
import { referencedTable } from '@/components/query-builder/sql-builder'
import { openQueryBuilder, supportsQueryBuilder } from '@/components/query-builder/store'
import { COL_LIMIT, TableNode, handleColumn, type TableNodeData } from './TableNode'
import { HEADER_H, COL_H, NODE_W, autoLayout, erdToSvg, type Point, type SvgColors } from './erd-layout'
import {
  addColumnSql,
  addForeignKeySql,
  alterColumnSql,
  createTableSql,
  dropColumnSql,
  dropForeignKeySql,
  dropTableSql,
  isErdEditable,
} from './erd-ddl'
import {
  ColumnDialog,
  CreateTableDialog,
  DdlPreviewDialog,
  ForeignKeyDialog,
  tryDdl,
  type ColumnDialogState,
  type DdlRequest,
  type FkDialogState,
} from './ErdDialogs'

type Props = { connectionId: string; onNavigate: (page: 'sql-editor' | 'tables') => void }

type FkEdgeData = { table: string; fk: NonNullable<SchemaTable['foreignKeys']>[number] }

const nodeTypes: NodeTypes = { tableNode: TableNode }

function MiniMapNode({ x, y, width, height, color, strokeColor }: MiniMapNodeProps) {
  const headerH = height * 0.15
  const lineCount = Math.max(1, Math.round((height - headerH) / (height * 0.08)))
  const lineH = 1.5
  const pad = width * 0.1
  const lineW = width * 0.6
  const gap = (height - headerH - lineCount * lineH) / (lineCount + 1)

  return (
    <g transform={`translate(${x}, ${y})`}>
      <rect width={width} height={height} rx={2} fill={color} stroke={strokeColor} strokeWidth={1} />
      <rect width={width} height={headerH} rx={2} fill={strokeColor} opacity={0.4} />
      {Array.from({ length: lineCount }, (_, i) => (
        <rect
          key={i}
          x={pad}
          y={headerH + gap * (i + 1) + lineH * i}
          width={lineW}
          height={lineH}
          fill={strokeColor}
          opacity={0.5}
        />
      ))}
    </g>
  )
}

const nodeHeight = (n: Node<TableNodeData>) => {
  const d = n.data
  const hasMore = !d.isExpanded && d.table.columns.length > COL_LIMIT
  return HEADER_H + d.visibleColCount * COL_H + (hasMore ? COL_H : 0) + 8
}

function buildNodesAndEdges(
  tables: SchemaTable[],
  expandedNodes: Set<string>,
  editable: boolean,
  handlers: Pick<TableNodeData, 'onToggleExpand' | 'onClickTable' | 'onAddColumn' | 'onEditColumn' | 'onDropColumn' | 'onDropTable'>,
): { nodes: Node<TableNodeData>[]; edges: Edge[] } {
  const nodes: Node<TableNodeData>[] = tables.map((table) => {
    const isExpanded = expandedNodes.has(table.name)
    return {
      id: table.name,
      type: 'tableNode',
      position: { x: 0, y: 0 },
      data: {
        table,
        visibleColCount: isExpanded ? table.columns.length : Math.min(COL_LIMIT, table.columns.length),
        isExpanded,
        editable,
        ...handlers,
      },
      style: { width: NODE_W },
      sourcePosition: Position.Right,
      targetPosition: Position.Left,
    }
  })

  const edges: Edge[] = []
  for (const table of tables) {
    for (const fk of table.foreignKeys ?? []) {
      const target = referencedTable(tables, fk)
      if (!target) continue
      edges.push({
        id: `${table.name}-${fk.name || target.name}-${fk.fields.join(',')}`,
        source: table.name,
        target: target.name,
        sourceHandle: 't-out',
        targetHandle: 't-in',
        type: 'smoothstep',
        animated: false,
        data: { table: table.name, fk } satisfies FkEdgeData,
        interactionWidth: editable ? 16 : 0,
        ...(editable ? { className: 'cursor-pointer' } : {}),
        style: { stroke: 'var(--color-muted-foreground)', strokeWidth: 1.5, opacity: 0.5 },
        markerEnd: { type: MarkerType.ArrowClosed, color: 'var(--color-muted-foreground)', width: 16, height: 16 },
        label: fk.fields.join(', '),
        labelStyle: { fill: 'var(--color-muted-foreground)', fontSize: 9, fontFamily: 'var(--font-mono)' },
        labelBgStyle: { fill: 'var(--color-background)', fillOpacity: 0.8 },
      })
    }
  }

  return { nodes, edges }
}

// ── Persisted positions ──────────────────────────

const positionsKey = (connectionId: string, database: string | null) => `dblumi.erd.positions:${connectionId}:${database ?? ''}`

function loadPositions(key: string): Record<string, Point> {
  try {
    const raw = localStorage.getItem(key)
    const parsed = raw ? (JSON.parse(raw) as unknown) : null
    return parsed && typeof parsed === 'object' ? (parsed as Record<string, Point>) : {}
  } catch {
    return {}
  }
}

function savePositions(key: string, nodes: Array<Pick<Node, 'id' | 'position'>>) {
  try {
    localStorage.setItem(key, JSON.stringify(Object.fromEntries(nodes.map((n) => [n.id, { x: Math.round(n.position.x), y: Math.round(n.position.y) }]))))
  } catch { /* storage full or disabled */ }
}

/** Places nodes: kept position, else saved, else auto-layout (all new) or a column right of the diagram (a few new). */
function placeNodes(next: Node<TableNodeData>[], edges: Edge[], known: Map<string, Point>, saved: Record<string, Point>): Node<TableNodeData>[] {
  const pos = new Map<string, Point>()
  for (const n of next) {
    const p = known.get(n.id) ?? saved[n.id]
    if (p) pos.set(n.id, p)
  }
  const missing = next.filter((n) => !pos.has(n.id))
  if (missing.length > 0) {
    if (pos.size === 0) {
      const auto = autoLayout(next.map((n) => ({ id: n.id, height: nodeHeight(n) })), edges.map((e) => ({ from: e.source, to: e.target })))
      for (const [id, p] of Object.entries(auto)) pos.set(id, p)
    } else {
      const placed = [...pos.values()]
      const x = Math.max(...placed.map((p) => p.x)) + NODE_W + 120
      let y = Math.min(...placed.map((p) => p.y))
      for (const n of missing) { pos.set(n.id, { x, y }); y += nodeHeight(n) + 40 }
    }
  }
  return next.map((n) => ({ ...n, position: pos.get(n.id) ?? { x: 0, y: 0 } }))
}

// ── Export ───────────────────────────────────────

/** Theme variables may be oklch(): paint them on a canvas to get plain rgb for the standalone SVG. */
function cssColor(variable: string, fallback: string): string {
  try {
    const probe = document.createElement('span')
    probe.style.color = `var(${variable}, ${fallback})`
    document.body.appendChild(probe)
    const computed = getComputedStyle(probe).color
    probe.remove()
    const ctx = document.createElement('canvas').getContext('2d', { willReadFrequently: true })
    if (!ctx) return computed || fallback
    ctx.fillStyle = computed
    ctx.fillRect(0, 0, 1, 1)
    const [r, g, b, a] = ctx.getImageData(0, 0, 1, 1).data
    return `rgba(${r},${g},${b},${((a ?? 255) / 255).toFixed(3)})`
  } catch {
    return fallback
  }
}

function themeColors(): SvgColors {
  return {
    background: cssColor('--color-background', '#ffffff'),
    card: cssColor('--color-card', '#ffffff'),
    header: cssColor('--color-surface-raised', '#f4f4f5'),
    border: cssColor('--color-border', '#d4d4d8'),
    text: cssColor('--color-foreground', '#18181b'),
    muted: cssColor('--color-muted-foreground', '#71717a'),
    pk: '#fbbf24',
    fk: '#60a5fa',
    edge: cssColor('--color-muted-foreground', '#71717a'),
  }
}

function download(blob: Blob, filename: string) {
  const url = URL.createObjectURL(blob)
  const a = document.createElement('a')
  a.href = url
  a.download = filename
  document.body.appendChild(a)
  a.click()
  a.remove()
  setTimeout(() => URL.revokeObjectURL(url), 1000)
}

function svgToPng(svg: string, width: number, height: number): Promise<Blob> {
  return new Promise((resolve, reject) => {
    const img = new Image()
    img.onload = () => {
      const scale = Math.min(2, 16384 / Math.max(width, height))
      const canvas = document.createElement('canvas')
      canvas.width = Math.ceil(width * scale)
      canvas.height = Math.ceil(height * scale)
      const ctx = canvas.getContext('2d')
      if (!ctx) { reject(new Error('canvas')); return }
      ctx.scale(scale, scale)
      ctx.drawImage(img, 0, 0, width, height)
      canvas.toBlob((b) => (b ? resolve(b) : reject(new Error('png'))), 'image/png')
    }
    img.onerror = () => reject(new Error('svg'))
    img.src = `data:image/svg+xml;charset=utf-8,${encodeURIComponent(svg)}`
  })
}

const EMPTY_TABLES: SchemaTable[] = []

export function ErdDiagram({ connectionId, onNavigate }: Props) {
  const { t } = useI18n()

  const activeDatabase = useEditorStore((s) => s.activeDatabase)
  const driver = useEditorStore((s) => s.connectionDrivers[connectionId])
  const canEdit = isErdEditable(driver)
  const [editMode, setEditMode] = useState(false)
  const editable = canEdit && editMode

  const { data: schema, isLoading } = useQuery({
    ...schemaQuery(connectionId, activeDatabase),
    staleTime: 5 * 60_000,
    retry: 1,
  })

  const [expandedNodes, setExpandedNodes] = useState<Set<string>>(new Set())
  const toggleExpand = useCallback((name: string) => {
    setExpandedNodes((prev) => {
      const next = new Set(prev)
      next.has(name) ? next.delete(name) : next.add(name)
      return next
    })
  }, [])

  const openTable = useEditorStore((s) => s.openTable)
  const handleClickTable = useCallback((name: string) => {
    openTable(name)
    onNavigate('sql-editor')
  }, [openTable, onNavigate])

  // ── Editing actions ──
  const [ddl, setDdl] = useState<DdlRequest | null>(null)
  const [creating, setCreating] = useState(false)
  const [columnDialog, setColumnDialog] = useState<ColumnDialogState | null>(null)
  const [fkDialog, setFkDialog] = useState<FkDialogState | null>(null)

  const propose = useCallback((title: string, build: () => string[], destructive = false) => {
    const statements = tryDdl(t, build)
    if (!statements) return false
    if (statements.length === 0) { toast.info(t('erd.noChange')); return false }
    setDdl({ title, statements, destructive })
    return true
  }, [t])

  const handlers = useMemo(() => ({
    onToggleExpand: toggleExpand,
    onClickTable: handleClickTable,
    onAddColumn: (table: SchemaTable) => setColumnDialog({ mode: 'add', table }),
    onEditColumn: (table: SchemaTable, column: SchemaTable['columns'][number]) => setColumnDialog({ mode: 'edit', table, column }),
    onDropColumn: (table: SchemaTable, column: SchemaTable['columns'][number]) =>
      propose(t('erd.dropColumnTitle', { column: `${table.name}.${column.name}` }), () => dropColumnSql(driver, table.name, column.name), true),
    onDropTable: (table: SchemaTable) => propose(t('erd.dropTableTitle', { table: table.name }), () => dropTableSql(driver, table.name), true),
  }), [toggleExpand, handleClickTable, propose, driver, t])

  const allTables = schema?.tables ?? EMPTY_TABLES

  const { nodes: initialNodes, edges: initialEdges } = useMemo(
    () => buildNodesAndEdges(allTables, expandedNodes, editable, handlers),
    [allTables, expandedNodes, editable, handlers],
  )

  const [nodes, setNodes, onNodesChange] = useNodesState<Node<TableNodeData>>([])
  const [edges, setEdges, onEdgesChange] = useEdgesState<Edge>([])
  const [rf, setRf] = useState<ReactFlowInstance<Node<TableNodeData>, Edge> | null>(null)

  const storageKey = positionsKey(connectionId, activeDatabase)
  const placedKey = useRef<string | null>(null)

  // Sync when data changes (expand/collapse, edit mode, new schema), keeping positions.
  useEffect(() => {
    setNodes((prev) => {
      const sameDiagram = placedKey.current === storageKey
      const known = new Map(sameDiagram ? prev.map((n) => [n.id, n.position] as const) : [])
      return placeNodes(initialNodes, initialEdges, known, loadPositions(storageKey))
    })
    placedKey.current = storageKey
    setEdges(initialEdges)
  }, [initialNodes, initialEdges, setNodes, setEdges, storageKey])

  const nodesRef = useRef(nodes)
  nodesRef.current = nodes

  const onNodeDragStop = useCallback((_: unknown, __: Node, dragged: Node[]) => {
    const moved = new Map(dragged.map((n) => [n.id, n.position]))
    savePositions(storageKey, nodesRef.current.map((n) => ({ id: n.id, position: moved.get(n.id) ?? n.position })))
  }, [storageKey])

  const runAutoLayout = useCallback(() => {
    const current = nodesRef.current
    const auto = autoLayout(current.map((n) => ({ id: n.id, height: nodeHeight(n) })), edges.map((e) => ({ from: e.source, to: e.target })))
    const next = current.map((n) => ({ ...n, position: auto[n.id] ?? n.position }))
    setNodes(next)
    savePositions(storageKey, next)
    setTimeout(() => void rf?.fitView({ padding: 0.15, duration: 300 }), 50)
  }, [edges, setNodes, storageKey, rf])

  const exportImage = useCallback(async (format: 'svg' | 'png') => {
    const current = nodesRef.current
    const byId = new Map(allTables.map((tb) => [tb.name, tb]))
    const tables = current.flatMap((n) => {
      const tb = byId.get(n.id)
      if (!tb) return []
      const visible = tb.columns.slice(0, n.data.visibleColCount)
      const fkCols = new Set((tb.foreignKeys ?? []).flatMap((fk) => fk.fields))
      return [{
        id: n.id,
        name: tb.name,
        x: n.position.x,
        y: n.position.y,
        columns: visible.map((c) => ({ name: c.name, type: c.dataType, pk: c.primaryKey, fk: fkCols.has(c.name) })),
        more: tb.columns.length - visible.length,
      }]
    })
    const links = edges.map((e) => ({ from: e.source, to: e.target, ...(typeof e.label === 'string' ? { label: e.label } : {}) }))
    const { svg, width, height } = erdToSvg(tables, links, themeColors())
    const base = `erd-${(activeDatabase ?? 'schema').replace(/[^\w.-]+/g, '_')}`
    try {
      if (format === 'svg') download(new Blob([svg], { type: 'image/svg+xml' }), `${base}.svg`)
      else download(await svgToPng(svg, width, height), `${base}.png`)
    } catch {
      toast.error(t('erd.exportFailed'))
    }
  }, [allTables, edges, activeDatabase, t])

  const onConnect = useCallback((c: Connection) => {
    const source = allTables.find((tb) => tb.name === c.source)
    const target = allTables.find((tb) => tb.name === c.target)
    const sourceColumn = handleColumn(c.sourceHandle)
    const targetColumn = handleColumn(c.targetHandle)
    if (!source || !target || !sourceColumn || !targetColumn) return
    // Drag from the referencing column to the referenced one; flip when only the start is a key.
    const isPk = (tb: SchemaTable, col: string) => tb.columns.some((x) => x.name === col && x.primaryKey)
    const flip = isPk(source, sourceColumn) && !isPk(target, targetColumn)
    setFkDialog(flip
      ? { source: target, target: source, sourceColumn: targetColumn, targetColumn: sourceColumn }
      : { source, target, sourceColumn, targetColumn })
  }, [allTables])

  const onEdgeClick = useCallback((_: unknown, edge: Edge) => {
    if (!editable) return
    const data = edge.data as FkEdgeData | undefined
    if (!data) return
    if (!data.fk.name) { toast.error(t('erd.unnamedFk')); return }
    propose(
      t('erd.dropFkTitle', { name: data.fk.name }),
      () => dropForeignKeySql(driver, data.table, data.fk.name),
      true,
    )
  }, [editable, driver, propose, t])

  if (isLoading) {
    return (
      <div className="rounded-lg border border-border bg-card p-4 relative">
        <div className="grid grid-cols-3 gap-6 h-[480px]">
          {[...Array(6)].map((_, i) => (
            <div key={i} className="space-y-2 p-3 rounded-md border border-border bg-surface-raised/30">
              <Skeleton className="h-4 w-3/4" />
              <div className="space-y-1.5 pt-2">
                <Skeleton className="h-3 w-full" />
                <Skeleton className="h-3 w-5/6" />
                <Skeleton className="h-3 w-4/6" />
                <Skeleton className="h-3 w-3/4" />
              </div>
            </div>
          ))}
        </div>
        <div className="absolute inset-0 flex items-center justify-center text-xs text-muted-foreground pointer-events-none">Loading…</div>
      </div>
    )
  }

  const dialogs = (
    <>
      <CreateTableDialog
        open={creating}
        driver={driver}
        onClose={() => setCreating(false)}
        onSubmit={(name, columns) => {
          if (propose(t('erd.createTableTitle', { table: name }), () => createTableSql(driver, name, columns))) setCreating(false)
        }}
      />
      <ColumnDialog
        state={columnDialog}
        driver={driver}
        onClose={() => setColumnDialog(null)}
        onAdd={(table, column) => {
          if (propose(t('erd.addColumnTitle', { column: `${table.name}.${column.name}` }), () => addColumnSql(driver, table.name, column))) setColumnDialog(null)
        }}
        onEdit={(table, before, after) => {
          const ok = propose(
            t('erd.editColumn', { column: `${table.name}.${before.name}` }),
            () => alterColumnSql(driver, table.name, { name: before.name, type: before.dataType, nullable: before.nullable }, after),
          )
          if (ok) setColumnDialog(null)
        }}
      />
      <ForeignKeyDialog
        state={fkDialog}
        driver={driver}
        onClose={() => setFkDialog(null)}
        onSubmit={(fk) => {
          if (propose(t('erd.addFkTitle', { name: fk.name }), () => addForeignKeySql(driver, fk))) setFkDialog(null)
        }}
      />
      <DdlPreviewDialog request={ddl} connectionId={connectionId} database={activeDatabase} onClose={() => setDdl(null)} />
    </>
  )

  const toolbar = (
    <div className="flex items-center gap-1">
      {canEdit && (
        <Button
          variant={editMode ? 'default' : 'ghost'}
          size="sm"
          className="h-7 gap-1.5 text-xs"
          onClick={() => setEditMode((v) => !v)}
          aria-pressed={editMode}
        >
          <Pencil className="h-3 w-3" />
          {t('erd.editMode')}
        </Button>
      )}
      {editable && (
        <Button variant="ghost" size="sm" className="h-7 gap-1.5 text-xs" onClick={() => setCreating(true)}>
          <Plus className="h-3 w-3" />
          {t('erd.newTable')}
        </Button>
      )}
      {allTables.length > 0 && (
        <>
          {supportsQueryBuilder(driver) && (
            <Button variant="ghost" size="sm" className="h-7 gap-1.5 text-xs" onClick={() => openQueryBuilder({ connectionId, database: activeDatabase })}>
              <Workflow className="h-3 w-3" />
              {t('qb.title')}
            </Button>
          )}
          <Button variant="ghost" size="sm" className="h-7 gap-1.5 text-xs" onClick={runAutoLayout}>
            <LayoutGrid className="h-3 w-3" />
            {t('erd.autoLayout')}
          </Button>
          <DropdownMenu>
            <DropdownMenuTrigger asChild>
              <Button variant="ghost" size="sm" className="h-7 gap-1.5 text-xs">
                <Download className="h-3 w-3" />
                {t('erd.export')}
              </Button>
            </DropdownMenuTrigger>
            <DropdownMenuContent align="end">
              <DropdownMenuItem onClick={() => void exportImage('png')}>PNG</DropdownMenuItem>
              <DropdownMenuItem onClick={() => void exportImage('svg')}>SVG</DropdownMenuItem>
            </DropdownMenuContent>
          </DropdownMenu>
        </>
      )}
    </div>
  )

  if (allTables.length === 0) {
    return (
      <div className="rounded-lg border border-border bg-card p-4">
        <div className="flex items-center justify-between mb-2">
          <span className="text-sm font-medium">{t('overview.erd')}</span>
          {toolbar}
        </div>
        <div className="h-32 flex items-center justify-center text-xs text-muted-foreground">{t('overview.noSchema')}</div>
        {dialogs}
      </div>
    )
  }

  return (
    <div className="rounded-lg border border-border bg-card p-4">
      <div className="flex flex-wrap items-center justify-between gap-2 mb-2">
        <div className="flex min-w-0 flex-col">
          <span className="text-sm font-medium">{t('overview.erd')}</span>
          <span className="text-[10px] text-muted-foreground">{editable ? t('erd.editHint') : t('overview.erdHint')}</span>
        </div>
        {toolbar}
      </div>
      <div className="rounded border border-border bg-surface h-[520px]">
        <ReactFlow
          nodes={nodes}
          edges={edges}
          onNodesChange={onNodesChange}
          onEdgesChange={onEdgesChange}
          onNodeDragStop={onNodeDragStop}
          onInit={setRf}
          onConnect={onConnect}
          onEdgeClick={onEdgeClick}
          nodesConnectable={editable}
          connectionMode={ConnectionMode.Loose}
          deleteKeyCode={null}
          nodeTypes={nodeTypes}
          fitView
          fitViewOptions={{ padding: 0.15 }}
          minZoom={0.1}
          maxZoom={3}
          proOptions={{ hideAttribution: true }}
          defaultEdgeOptions={{ type: 'smoothstep' }}
          connectionLineStyle={{ stroke: 'var(--color-primary)', strokeWidth: 1.5 }}
        >
          <Background variant={BackgroundVariant.Dots} gap={20} size={1} color="var(--color-border-subtle)" />
          <Controls
            showInteractive={false}
            className="erd-controls"
          />
          <MiniMap
            nodeColor="var(--color-surface-raised)"
            nodeStrokeColor="var(--color-border)"
            maskColor="rgba(0, 0, 0, 0.6)"
            className="erd-minimap"
            nodeComponent={MiniMapNode}
          />
        </ReactFlow>
      </div>
      {dialogs}
    </div>
  )
}
