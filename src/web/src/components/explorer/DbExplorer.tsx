import { createContext, useCallback, useContext, useEffect, useMemo, useRef, useState, useSyncExternalStore, type ReactNode } from 'react'
import type { SyncPreset } from '@/components/sync/SyncDialog'
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query'
import { toast } from 'sonner'
import {
  ArrowLeftRight,
  Copy,
  History,
  Share2,
  Braces,
  Check,
  ChevronDown,
  ChevronRight,
  Columns3,
  Database,
  Download,
  Eye,
  FileCode2,
  FileUp,
  Folder,
  FolderOpen,
  FolderPlus,
  FolderTree,
  GitCompareArrows,
  Key,
  Layers,
  LayoutDashboard,
  Palette,
  Loader2,
  Pencil,
  Play,
  Plus,
  Globe,
  RefreshCw,
  Search,
  Settings2,
  SquareTerminal,
  Table2,
  Trash2,
  Upload,
  UserPlus,
  Workflow,
  X,
} from 'lucide-react'
import { openQueryBuilder, supportsQueryBuilder } from '@/components/query-builder/store'
import { canCompare } from '@/api/compare'
import { openCompare } from '@/stores/compare.store'
import { BookOpen, CalendarClock, RefreshCcw, Sparkles, Users } from 'lucide-react'
import { openAiGenerate } from '@/components/ai-generate/ai-generate.store'
import { openTasks } from '@/components/tasks/tasks.store'
import {
  connectionsApi,
  isViewType,
  schemaQuery,
  tableLooksQuery,
  type Connection,
  type DbDriver,
  type SchemaFunction,
  type SchemaTable,
  type TableLook,
} from '@/api/connections'
import { savedQueriesApi, type SavedQuery } from '@/api/saved-queries'
import { connectionFoldersApi, connectionFoldersQuery, type ConnectionFolder, type FolderInput } from '@/api/connection-folders'
import { IconPicker, LOOK_HEX, LookIcon, isLookColor } from '@/components/ui/look'
import { EmptyScene } from '@/components/ui/empty-scene'
import { ShareQueryDialog } from '@/components/saved-queries/ShareQueryDialog'
import { TimelineModal } from '@/components/saved-queries/TimelineModal'
import { useEditorStore, type DbTarget } from '@/stores/editor.store'
import { useAuthStore } from '@/stores/auth.store'
import { dropStatement, previewQuery } from '@/lib/query-dialect'
import { runStatement } from '@/lib/run-statement'
import { driverCaps } from '@/lib/drivers'
import { cn } from '@/lib/utils'
import { useI18n, type TranslationKey } from '@/i18n'
import {
  ContextMenu,
  ContextMenuContent,
  ContextMenuItem,
  ContextMenuSeparator,
  ContextMenuSub,
  ContextMenuSubContent,
  ContextMenuSubTrigger,
  ContextMenuTrigger,
} from '@/components/ui/context-menu'
import { Dialog, DialogContent, DialogFooter, DialogHeader, DialogTitle } from '@/components/ui/dialog'
import { Sheet, SheetContent, SheetHeader, SheetTitle } from '@/components/ui/sheet'
import { Tooltip, TooltipContent, TooltipTrigger, Tip } from '@/components/ui/tooltip'
import { Input } from '@/components/ui/input'
import { Button } from '@/components/ui/button'
import { Skeleton } from '@/components/ui/skeleton'
import { SlideToConfirm } from '@/components/ui/slide-to-confirm'
import { ConnectionGlyph, DriverIcon } from '@/components/ui/driver-icon'
import { useSidebar } from '@/components/ui/sidebar'
import { TableStructureEditor } from '@/components/schema/TableStructureEditor'
import type { StructureDialect } from '@/lib/structure-ddl'
import { can, canManageConnection, useCan } from '@/lib/permissions'
import { Checkbox } from '@/components/ui/checkbox'
import type { ApiFolder, ApiRequest, CollectionDetail } from '@/lib/api-client/types'
import { openApiDialog, useApiCollections, useCollection } from '@/components/api/api.store'
import { MethodBadge } from '@/components/api/common'
import { childrenOf } from '@/components/api/run'
import {
  copyRequestAsCurl, duplicateRequest, exportCollection, newFolder as newApiFolder, newRequestDraft, openRequest,
  removeFolder as removeApiFolder, removeRequest, renameFolder, renameRequest,
} from '@/components/api/actions'
import { deepHits, foldedIncludes, hasDatabaseLevel, useDeepCatalog, useWarming, type DeepHits } from './deep-index'
import { fold } from '@/lib/search'
import { useExplorerReveal, usePalette } from '@/stores/palette.store'

// ── Model ───────────────────────────────────────────────────────────────

export { hasDatabaseLevel }

type Category = 'tables' | 'views' | 'matviews' | 'functions'

const CATEGORY_LABEL: Record<Category, TranslationKey> = {
  tables: 'explorer.tables',
  views: 'explorer.views',
  matviews: 'explorer.matviews',
  functions: 'explorer.functions',
}

type DropTarget = { target: DbTarget; name: string; type: 'table' | 'view' | 'materialized_view' | 'function' | 'procedure' }

const SEP = '\u001f'
const STORAGE_KEY = 'dblumi.explorer.expanded'

function scopeKey(target: DbTarget): string {
  return `${target.connectionId}${SEP}${target.database ?? ''}`
}

function sameTarget(a: DbTarget, connectionId: string | null | undefined, database: string | null | undefined): boolean {
  return a.connectionId === connectionId && (a.database ?? null) === (database ?? null)
}

/** `schema.name` minus the schema, once grouped under it. */
function shortName(name: string, schema: string | undefined): string {
  return schema && name.startsWith(`${schema}.`) ? name.slice(schema.length + 1) : name
}

/** `filter`: folded (no accents, no case). */
/** Ctrl or ?, as the keyboard says it. */
export function modKeyLabel(): string {
  return typeof navigator !== 'undefined' && /Mac|iPhone|iPad/.test(navigator.platform) ? '\u2318' : 'Ctrl '
}

function matches(filter: string, name: string): boolean {
  return foldedIncludes(filter, name)
}

// ── Shared state ─────────────────────────────────────────────────────────

type ExplorerCtx = {
  expanded: Set<string>
  toggle: (key: string) => void
  /** Expanded, or opened by the filter to show what it found inside. */
  isOpen: (key: string) => boolean
  filter: string
  /** What the filter finds inside the connections; null without a filter. */
  deep: DeepHits | null
  driverOf: (connectionId: string) => DbDriver | undefined
  connectionOf: (connectionId: string) => Connection | undefined
  openTable: (target: DbTarget, name: string) => void
  openFunction: (target: DbTarget, fn: SchemaFunction) => void
  openStructure: (target: DbTarget, table: SchemaTable) => void
  importCsv: (target: DbTarget, table: string) => void
  importWizard: (target: DbTarget) => void
  sync: (preset?: SyncPreset) => void
  dump: (target: DbTarget, tables: string[], includeData: boolean) => void
  askDrop: (drop: DropTarget) => void
  createDatabase: (conn: Connection) => void
  dropDatabase: (conn: Connection, database: string) => void
  /** Opens a connection and the folders holding it. */
  reveal: (connectionId: string) => void
  /** The colour, pictogram and (when allowed) name of a database, in one dialog. */
  editDatabase: (conn: Connection, database: string, look: TableLook | undefined) => void
  /** Opens the overview page of a database (or of a connection without databases). */
  overview: ((target: DbTarget) => void) | undefined
  duplicateConnection: (conn: Connection) => void
  editConnection: (conn: Connection) => void
  deleteConnection: (conn: Connection) => void
  /** Folders: their tree (by parent, '' the root), what the search leaves shown. */
  tree: FolderTree
  visible: { folders: Set<string>; connections: Set<string> } | null
  folders: ConnectionFolder[]
  folderOf: (connectionId: string) => string | null
  /** Holds `manage_connections`: keeps the shared folders. */
  canShareFolders: boolean
  queriesOf: (connectionId: string) => SavedQuery[]
  canManage: (conn: Connection) => boolean
  editLook: (target: DbTarget, table: string, look: TableLook | undefined) => void
  /** Where a dragged connection or folder would land ('' the root). */
  dropOver: string | null
  setDropOver: (key: string | null) => void
  moveConnection: (connectionId: string, folderId: string | null) => void
  moveFolder: (folderId: string, parentId: string | null) => void
  newFolder: (parentId: string | null) => void
  editFolder: (folder: ConnectionFolder) => void
  deleteFolder: (folder: ConnectionFolder) => void
  queryAction: (action: QueryAction, query: SavedQuery) => void
  userId: string | undefined
}

type QueryAction = 'rename' | 'duplicate' | 'timeline' | 'share' | 'delete'

type FolderTree = { sub: Map<string, ConnectionFolder[]>; conns: Map<string, Connection[]>; parent: Map<string, string | null> }

const Ctx = createContext<ExplorerCtx | null>(null)

function useExplorer(): ExplorerCtx {
  const ctx = useContext(Ctx)
  if (!ctx) throw new Error('useExplorer outside DbExplorer')
  return ctx
}

function loadExpanded(): Set<string> {
  try {
    const raw = localStorage.getItem(STORAGE_KEY)
    return new Set(raw ? (JSON.parse(raw) as string[]) : [])
  } catch {
    return new Set()
  }
}

// ── Row ──────────────────────────────────────────────────────────────────

function Row({
  depth,
  open,
  onToggle,
  onClick,
  onAuxOpen,
  icon,
  label,
  meta,
  active,
  actions,
  title,
  className,
  draggable,
  onDragStart,
  drop,
}: {
  depth: number
  /** undefined: a leaf. */
  open?: boolean | undefined
  onToggle?: (() => void) | undefined
  onClick?: (() => void) | undefined
  /** Middle click. */
  onAuxOpen?: (() => void) | undefined
  icon: ReactNode
  label: ReactNode
  meta?: ReactNode
  active?: boolean | undefined
  actions?: ReactNode
  title?: string | undefined
  className?: string | undefined
  draggable?: boolean | undefined
  onDragStart?: ((e: React.DragEvent) => void) | undefined
  /** Accepts the tables of another database dragged here (see `useTableDrop`). */
  drop?: TableDrop | undefined
}) {
  const primary = onClick ?? onToggle
  return (
    <Tip label={title} side="right" align="start"><div
      role="treeitem"
      aria-expanded={open}
      aria-selected={active ?? false}
      draggable={draggable}
      onDragStart={onDragStart}
      onDragEnter={drop?.onDragEnter}
      onDragOver={drop?.onDragOver}
      onDragLeave={drop?.onDragLeave}
      onDrop={drop?.onDrop}
      onClick={() => primary?.()}
      onMouseDown={(e) => { if (e.button === 1 && onAuxOpen) e.preventDefault() }}
      onAuxClick={(e) => { if (e.button === 1 && onAuxOpen) { e.preventDefault(); onAuxOpen() } }}
      onKeyDown={(e) => {
        if (e.key === 'Enter') primary?.()
        else if (e.key === 'ArrowRight' && open === false) onToggle?.()
        else if (e.key === 'ArrowLeft' && open === true) onToggle?.()
      }}
      tabIndex={0}
      className={cn(
        'group/row relative flex h-[26px] items-center gap-1.5 rounded-md pr-1.5 text-[12px] cursor-pointer select-none outline-none',
        'text-sidebar-foreground/75 hover:bg-sidebar-accent hover:text-sidebar-foreground focus-visible:ring-1 focus-visible:ring-sidebar-ring',
        active && 'bg-primary/10 text-sidebar-foreground font-medium before:absolute before:left-0 before:top-1 before:bottom-1 before:w-0.5 before:rounded-full before:bg-primary',
        drop?.over && 'bg-primary/15 text-sidebar-foreground ring-1 ring-primary/60',
        className,
      )}
      style={{ paddingLeft: 4 + depth * 12 }}
    >
      <span
        className="flex h-4 w-4 flex-shrink-0 items-center justify-center rounded text-text-muted hover:text-foreground"
        onClick={(e) => { if (open !== undefined && onClick) { e.stopPropagation(); onToggle?.() } }}
      >
        {open === undefined ? null : open ? <ChevronDown className="h-3 w-3" /> : <ChevronRight className="h-3 w-3" />}
      </span>
      <span className="flex h-3.5 w-3.5 flex-shrink-0 items-center justify-center">{icon}</span>
      <span className="min-w-0 flex-1 truncate">{label}</span>
      {meta !== undefined && meta !== null && (
        <span className={cn('flex-shrink-0 text-[10px] tabular-nums text-text-muted/70', actions && 'group-hover/row:hidden')}>{meta}</span>
      )}
      {actions && <span className="hidden flex-shrink-0 items-center gap-0.5 group-hover/row:flex">{actions}</span>}
    </div></Tip>
  )
}

function RowAction({ label, onClick, children }: { label: string; onClick: () => void; children: ReactNode }) {
  return (
    <Tooltip>
      <TooltipTrigger asChild>
        <button
          type="button"
          aria-label={label}
          onClick={(e) => { e.stopPropagation(); onClick() }}
          className="flex h-5 w-5 items-center justify-center rounded text-text-muted hover:bg-sidebar-border hover:text-foreground"
        >
          {children}
        </button>
      </TooltipTrigger>
      <TooltipContent side="right">{label}</TooltipContent>
    </Tooltip>
  )
}

function Loading({ depth }: { depth: number }) {
  return (
    <div className="space-y-1.5 py-1.5 pr-2" style={{ paddingLeft: 24 + depth * 12 }}>
      {[0, 1, 2].map((i) => (
        <Skeleton key={i} className="h-3" style={{ width: `${55 + i * 12}%` }} />
      ))}
    </div>
  )
}

function ErrorRow({ depth, error, onRetry }: { depth: number; error: unknown; onRetry: () => void }) {
  const { t } = useI18n()
  return (
    <div className="my-1 mr-1 rounded-md border border-destructive/40 bg-destructive/10 px-2 py-1.5" style={{ marginLeft: 20 + depth * 12 }}>
      <p className="break-words text-[11px] text-destructive">{error instanceof Error ? error.message : t('common.schemaError')}</p>
      <button onClick={onRetry} className="mt-1 text-[11px] text-text-muted underline hover:text-foreground">{t('common.retry')}</button>
    </div>
  )
}

function Empty({ depth, children }: { depth: number; children: ReactNode }) {
  return <p className="py-1 text-[11px] italic text-text-muted/70" style={{ paddingLeft: 24 + depth * 12 }}>{children}</p>
}

// ── Drag and drop between databases ─────────────────────────────────────

const TABLE_MIME = 'application/x-dblumi-table'

type DraggedTable = DbTarget & { name: string }

type TableDrop = {
  over: boolean
  onDragEnter: (e: React.DragEvent) => void
  onDragOver: (e: React.DragEvent) => void
  onDragLeave: (e: React.DragEvent) => void
  onDrop: (e: React.DragEvent) => void
}

/**
 * A database (or a connection without databases) takes the tables dragged from
 * another one: the sync wizard opens on them. `onHover`: a collapsed node opens
 * after a moment, to reach a database further down.
 */
function useTableDrop(target: DbTarget, enabled: boolean, onHover?: () => void): TableDrop | undefined {
  const ex = useExplorer()
  const [over, setOver] = useState(false)
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null)
  const clear = () => { if (timer.current) clearTimeout(timer.current); timer.current = null }
  useEffect(() => clear, [])
  if (!enabled) return undefined
  const accepts = (e: React.DragEvent) => e.dataTransfer.types.includes(TABLE_MIME)
  return {
    over,
    onDragEnter: (e) => {
      if (!accepts(e)) return
      e.preventDefault()
      setOver(true)
      if (onHover && !timer.current) timer.current = setTimeout(onHover, 700)
    },
    onDragOver: (e) => {
      if (!accepts(e)) return
      e.preventDefault()
      e.dataTransfer.dropEffect = 'copy'
    },
    onDragLeave: (e) => {
      if (e.currentTarget.contains(e.relatedTarget as Node | null)) return
      setOver(false)
      clear()
    },
    onDrop: (e) => {
      setOver(false)
      clear()
      if (!accepts(e)) return
      e.preventDefault()
      let dragged: DraggedTable
      try { dragged = JSON.parse(e.dataTransfer.getData(TABLE_MIME)) as DraggedTable } catch { return }
      const conn = (id: string) => ex.connectionOf(id)
      const dbOf = (t: DbTarget) => t.database ?? conn(t.connectionId)?.database ?? null
      if (dragged.connectionId === target.connectionId && dbOf(dragged) === dbOf(target)) return
      ex.sync({
        source: { connectionId: dragged.connectionId, database: dragged.database ?? null },
        target,
        tables: [dragged.name],
      })
    },
  }
}

// ── Leaves ───────────────────────────────────────────────────────────────

function CompareMenu({ source }: { source: DbTarget }) {
  const { t } = useI18n()
  return (
    <ContextMenuSub>
      <ContextMenuSubTrigger className="gap-2 text-xs">
        <GitCompareArrows className="h-3.5 w-3.5" />
        {t('menu.compare')}
      </ContextMenuSubTrigger>
      <ContextMenuSubContent className="w-44">
        <ContextMenuItem className="text-xs" onClick={() => openCompare({ mode: 'schema', source })}>{t('menu.compareSchema')}</ContextMenuItem>
        <ContextMenuItem className="text-xs" onClick={() => openCompare({ mode: 'data', source })}>{t('menu.compareData')}</ContextMenuItem>
      </ContextMenuSubContent>
    </ContextMenuSub>
  )
}

function TableRow({ target, table, schema, depth, isProd }: { target: DbTarget; table: SchemaTable; schema?: string | undefined; depth: number; isProd: boolean }) {
  const canGenerate = useCan('generate_data')
  const ex = useExplorer()
  const { t } = useI18n()
  const key = `t:${scopeKey(target)}${SEP}${table.name}`
  const open = ex.expanded.has(key)
  const isView = isViewType(table.type)
  const caps = driverCaps(ex.driverOf(target.connectionId))
  const active = useEditorStore((s) => {
    const tab = s.tabs.find((x) => x.id === s.activeTabId)
    return !!tab && tab.kind === 'table' && tab.name === table.name && sameTarget(target, tab.connectionId, tab.database)
  })
  const Icon = table.type === 'materialized_view' ? Layers : isView ? Eye : Table2
  const tint = isProd ? 'text-destructive/70' : table.type === 'materialized_view' ? 'text-teal-400/80' : isView ? 'text-blue-400/80' : 'text-primary/80'
  const { data: looks } = useQuery(tableLooksQuery(target.connectionId))
  const look = looks?.find((l) => l.table === table.name && (l.database ?? '') === (target.database ?? ''))
  const conn = ex.connectionOf(target.connectionId)
  const lookColor = isLookColor(look?.color) ? LOOK_HEX[look.color] : undefined
  const glyph = look?.icon
    ? <LookIcon name={look.icon} color={look.color} className={cn('h-3.5 w-3.5', !lookColor && tint)} />
    : <Icon className={cn('h-3.5 w-3.5', !lookColor && tint)} style={lookColor ? { color: lookColor } : undefined} />

  return (
    <>
      <ContextMenu>
        <ContextMenuTrigger asChild>
          <div>
            <Row
              depth={depth}
              open={open}
              onToggle={() => ex.toggle(key)}
              onClick={() => ex.openTable(target, table.name)}
              onAuxOpen={() => ex.openTable(target, table.name)}
              icon={glyph}
              label={<span className="font-mono">{shortName(table.name, schema)}</span>}
              meta={table.columns.length || undefined}
              active={active}
              title={table.comment ? `${table.name} — ${table.comment}` : table.name}
              draggable
              onDragStart={(e) => {
                e.dataTransfer.setData('text/plain', table.name)
                e.dataTransfer.setData('application/x-dblumi-schema', 'table')
                if (caps.sync) {
                  const dragged: DraggedTable = { ...target, name: table.name }
                  e.dataTransfer.setData(TABLE_MIME, JSON.stringify(dragged))
                }
                e.dataTransfer.effectAllowed = 'copy'
              }}
            />
          </div>
        </ContextMenuTrigger>
        <ContextMenuContent className="w-56">
          <ContextMenuItem className="gap-2 text-xs" onClick={() => ex.openTable(target, table.name)}>
            <Table2 className="h-3.5 w-3.5" />
            {t('sq.open')}
          </ContextMenuItem>
          <ContextMenuItem className="gap-2 text-xs" onClick={() => useEditorStore.getState().openQueryOn(target, previewQuery(ex.driverOf(target.connectionId), table.name))}>
            <SquareTerminal className="h-3.5 w-3.5" />
            {t('menu.queryTable')}
          </ContextMenuItem>
          {supportsQueryBuilder(ex.driverOf(target.connectionId)) && (
            <ContextMenuItem className="gap-2 text-xs" onClick={() => openQueryBuilder({ ...target, tables: [table.name] })}>
              <Workflow className="h-3.5 w-3.5" />
              {t('qb.menu')}
            </ContextMenuItem>
          )}
          {!isView && caps.structureEditor && (<>
            <ContextMenuSeparator />
            <ContextMenuItem className="gap-2 text-xs" onClick={() => ex.openStructure(target, table)}>
              <Settings2 className="h-3.5 w-3.5" />
              {t('table.modifyStructure')}
            </ContextMenuItem>
          </>)}
          <ContextMenuSeparator />
          {!isView && caps.csvImport && (
            <ContextMenuSub>
              <ContextMenuSubTrigger className="gap-2 text-xs">
                <Upload className="h-3.5 w-3.5" />
                {t('menu.import')}
              </ContextMenuSubTrigger>
              <ContextMenuSubContent className="w-52">
                <ContextMenuItem className="gap-2 text-xs" onClick={() => ex.importCsv(target, table.name)}>
                  <Upload className="h-3.5 w-3.5" />
                  {t('table.importCsv')}
                </ContextMenuItem>
                {caps.importWizard && (
                  <ContextMenuItem className="gap-2 text-xs" onClick={() => ex.importWizard(target)}>
                    <FileUp className="h-3.5 w-3.5" />
                    {t('menu.importWizard')}
                  </ContextMenuItem>
                )}
              </ContextMenuSubContent>
            </ContextMenuSub>
          )}
          <ContextMenuSub>
            <ContextMenuSubTrigger className="gap-2 text-xs">
              <Download className="h-3.5 w-3.5" />
              {t('menu.export')}
            </ContextMenuSubTrigger>
            <ContextMenuSubContent className="w-52">
              <ContextMenuItem className="text-xs" onClick={() => ex.dump(target, [table.name], false)}>{t('dump.structureOnly')}</ContextMenuItem>
              <ContextMenuItem className="text-xs" onClick={() => ex.dump(target, [table.name], true)}>{t('dump.structureAndData')}</ContextMenuItem>
            </ContextMenuSubContent>
          </ContextMenuSub>
          {!isView && caps.csvImport && canGenerate && ex.driverOf(target.connectionId) !== 'mongodb' && (
            <ContextMenuItem className="gap-2 text-xs" onClick={() => openAiGenerate({ ...target, table: table.name })}>
              <Sparkles className="h-3.5 w-3.5" />
              {t('aiGen.menu')}
            </ContextMenuItem>
          )}
          <ContextMenuSeparator />
          <ContextMenuItem className="gap-2 text-xs" onClick={() => void navigator.clipboard?.writeText(table.name)}>
            <FileCode2 className="h-3.5 w-3.5" />
            {t('explorer.copyName')}
          </ContextMenuItem>
          {conn && ex.canManage(conn) && (
            <ContextMenuItem className="gap-2 text-xs" onClick={() => ex.editLook(target, table.name, look)}>
              <Palette className="h-3.5 w-3.5" />
              {t('tableLook.menu')}
            </ContextMenuItem>
          )}
          {caps.drop && (<>
            <ContextMenuSeparator />
            <ContextMenuItem
              className="gap-2 text-xs text-destructive focus:text-destructive"
              onClick={() => ex.askDrop({ target, name: table.name, type: table.type === 'materialized_view' ? 'materialized_view' : isView ? 'view' : 'table' })}
            >
              <Trash2 className="h-3.5 w-3.5" />
              {t('common.delete')}
            </ContextMenuItem>
          </>)}
        </ContextMenuContent>
      </ContextMenu>
      {open && (
        table.columns.length === 0
          ? <Empty depth={depth + 1}>{t('explorer.noColumns')}</Empty>
          : table.columns.map((col) => (
            <Tip key={col.name} side="right" align="start" label={`${col.name} ${col.dataType}${col.nullable ? '' : ' NOT NULL'}`}><div
              className="flex h-[22px] items-center gap-1.5 pr-1.5 text-[11px] text-text-muted"
              style={{ paddingLeft: 4 + (depth + 1) * 12 + 20 }}
            >
              {col.primaryKey ? <Key className="h-2.5 w-2.5 flex-shrink-0 text-warning" /> : <Columns3 className="h-2.5 w-2.5 flex-shrink-0 opacity-40" />}
              <span className="min-w-0 flex-1 truncate font-mono text-muted-foreground">{col.name}</span>
              <span className="max-w-[45%] flex-shrink-0 truncate font-mono text-[10px] opacity-60">{col.dataType}</span>
            </div></Tip>
          ))
      )}
    </>
  )
}

function FunctionRow({ target, fn, schema, depth, isProd }: { target: DbTarget; fn: SchemaFunction; schema?: string | undefined; depth: number; isProd: boolean }) {
  const ex = useExplorer()
  const { t } = useI18n()
  const caps = driverCaps(ex.driverOf(target.connectionId))
  const active = useEditorStore((s) => {
    const tab = s.tabs.find((x) => x.id === s.activeTabId)
    return !!tab && tab.kind === 'function' && tab.name === fn.name && sameTarget(target, tab.connectionId, tab.database)
  })
  const isProc = fn.kind === 'procedure'
  return (
    <ContextMenu>
      <ContextMenuTrigger asChild>
        <div>
          <Row
            depth={depth}
            onClick={() => ex.openFunction(target, fn)}
            onAuxOpen={() => ex.openFunction(target, fn)}
            icon={<Braces className={cn('h-3.5 w-3.5', isProc ? 'text-purple-400/80' : isProd ? 'text-destructive/70' : 'text-orange-400/80')} />}
            label={<span className="font-mono">{shortName(fn.name, schema)}</span>}
            meta={<span className="inline-block max-w-[80px] truncate align-bottom font-mono">{isProc ? 'proc' : fn.return_type || 'fn'}</span>}
            active={active}
            title={`${fn.name}(${fn.arguments ?? ''})${fn.return_type ? ` → ${fn.return_type}` : ''}`}
            draggable
            onDragStart={(e) => {
              const args = fn.arguments ? fn.arguments.split(',').map((a) => a.trim().split(/\s+/)[0]).filter(Boolean).join(', ') : ''
              e.dataTransfer.setData('text/plain', `${fn.name}(${args})`)
              e.dataTransfer.setData('application/x-dblumi-schema', 'function')
              e.dataTransfer.effectAllowed = 'copy'
            }}
          />
        </div>
      </ContextMenuTrigger>
      <ContextMenuContent className="w-48">
        <ContextMenuItem className="gap-2 text-xs" onClick={() => ex.openFunction(target, fn)}>
          <Braces className="h-3.5 w-3.5" />
          {t('sq.open')}
        </ContextMenuItem>
        <ContextMenuItem className="gap-2 text-xs" onClick={() => void navigator.clipboard?.writeText(fn.name)}>
          <FileCode2 className="h-3.5 w-3.5" />
          {t('explorer.copyName')}
        </ContextMenuItem>
        {caps.drop && (<>
          <ContextMenuSeparator />
          <ContextMenuItem
            className="gap-2 text-xs text-destructive focus:text-destructive"
            onClick={() => ex.askDrop({ target, name: fn.name, type: isProc ? 'procedure' : 'function' })}
          >
            <Trash2 className="h-3.5 w-3.5" />
            {t('common.delete')}
          </ContextMenuItem>
        </>)}
      </ContextMenuContent>
    </ContextMenu>
  )
}

// ── Categories (Tables / Views / Materialized views / Functions) ────────

function CategoryNode({
  target,
  category,
  schema,
  tables,
  functions,
  depth,
  isProd,
}: {
  target: DbTarget
  category: Category
  schema?: string | undefined
  tables: SchemaTable[]
  functions: SchemaFunction[]
  depth: number
  isProd: boolean
}) {
  const ex = useExplorer()
  const { t } = useI18n()
  const caps = driverCaps(ex.driverOf(target.connectionId))
  const key = `g:${scopeKey(target)}${SEP}${schema ?? ''}${SEP}${category}`
  // A filter shows every match without clicking through each folder.
  const open = ex.filter ? true : ex.expanded.has(key)
  const count = category === 'functions' ? functions.length : tables.length
  if (count === 0 && (ex.filter || category !== 'tables')) return null

  const icon = {
    tables: <Table2 className={cn('h-3.5 w-3.5', isProd ? 'text-destructive/60' : 'text-primary/60')} />,
    views: <Eye className="h-3.5 w-3.5 text-blue-400/60" />,
    matviews: <Layers className="h-3.5 w-3.5 text-teal-400/60" />,
    functions: <Braces className="h-3.5 w-3.5 text-orange-400/60" />,
  }[category]

  const newTable = () => ex.openStructure(target, { name: '', type: 'table', columns: [] })
  const row = (
    <Row
      depth={depth}
      open={open}
      onToggle={() => ex.toggle(key)}
      icon={icon}
      label={<span className="font-medium">{t(CATEGORY_LABEL[category])}</span>}
      meta={count}
      actions={category === 'tables' && caps.structureEditor
        ? <RowAction label={t('table.newTable')} onClick={newTable}><Plus className="h-3 w-3" /></RowAction>
        : undefined}
    />
  )

  return (
    <>
      {category === 'tables' ? (
        <ContextMenu>
          <ContextMenuTrigger asChild><div>{row}</div></ContextMenuTrigger>
          <ContextMenuContent className="w-52">
            {tables.length > 0 && supportsQueryBuilder(ex.driverOf(target.connectionId)) && (
              <ContextMenuItem className="gap-2 text-xs" onClick={() => openQueryBuilder(target)}>
                <Workflow className="h-3.5 w-3.5" />
                {t('qb.menu')}
              </ContextMenuItem>
            )}
            {tables.length > 0 && supportsQueryBuilder(ex.driverOf(target.connectionId)) && (caps.structureEditor || caps.importWizard || caps.sync) && <ContextMenuSeparator />}
            {caps.structureEditor && (
              <ContextMenuItem className="gap-2 text-xs" onClick={newTable}>
                <Plus className="h-3.5 w-3.5" />
                {t('table.newTable')}
              </ContextMenuItem>
            )}
            {caps.importWizard && (
              <ContextMenuItem className="gap-2 text-xs" onClick={() => ex.importWizard(target)}>
                <FileUp className="h-3.5 w-3.5" />
                {t('import.title')}
              </ContextMenuItem>
            )}
            {caps.sync && (
              <ContextMenuItem className="gap-2 text-xs" onClick={() => ex.sync({ source: target })}>
                <ArrowLeftRight className="h-3.5 w-3.5" />
                {t('sync.title')}
              </ContextMenuItem>
            )}
            {tables.length > 0 && (<>
              {(caps.structureEditor || caps.importWizard || caps.sync) && <ContextMenuSeparator />}
              <ContextMenuSub>
                <ContextMenuSubTrigger className="gap-2 text-xs">
                  <Download className="h-3.5 w-3.5" />
                  {t('dump.allTables')}
                </ContextMenuSubTrigger>
                <ContextMenuSubContent className="w-44">
                  <ContextMenuItem className="text-xs" onClick={() => ex.dump(target, tables.map((x) => x.name), false)}>{t('dump.structureOnly')}</ContextMenuItem>
                  <ContextMenuItem className="text-xs" onClick={() => ex.dump(target, tables.map((x) => x.name), true)}>{t('dump.structureAndData')}</ContextMenuItem>
                </ContextMenuSubContent>
              </ContextMenuSub>
            </>)}
          </ContextMenuContent>
        </ContextMenu>
      ) : row}
      {open && (category === 'functions'
        ? functions.map((fn, i) => <FunctionRow key={`${fn.kind}-${fn.name}-${i}`} target={target} fn={fn} schema={schema} depth={depth + 1} isProd={isProd} />)
        : tables.length === 0
          ? <Empty depth={depth + 1}>{t('common.noTableFound')}</Empty>
          : tables.map((tb) => <TableRow key={tb.name} target={target} table={tb} schema={schema} depth={depth + 1} isProd={isProd} />))}
    </>
  )
}

function Categories({ target, schema, tables, functions, depth, isProd }: {
  target: DbTarget
  schema?: string | undefined
  tables: SchemaTable[]
  functions: SchemaFunction[]
  depth: number
  isProd: boolean
}) {
  const props = { target, schema, functions, depth, isProd }
  return (
    <>
      <CategoryNode {...props} category="tables" tables={tables.filter((x) => !isViewType(x.type))} />
      <CategoryNode {...props} category="views" tables={tables.filter((x) => x.type === 'view')} />
      <CategoryNode {...props} category="matviews" tables={tables.filter((x) => x.type === 'materialized_view')} />
      <CategoryNode {...props} category="functions" tables={[]} />
    </>
  )
}

// ── Scope: the objects of one database (or of a connection without databases) ──

function ScopeContent({ target, depth, isProd }: { target: DbTarget; depth: number; isProd: boolean }) {
  const ex = useExplorer()
  const { t } = useI18n()
  const { data, isLoading, isError, error, refetch } = useQuery({ ...schemaQuery(target.connectionId, target.database ?? null), retry: 1 })

  const { tables, functions, schemas } = useMemo(() => {
    const tables = (data?.tables ?? []).filter((x) => matches(ex.filter, x.name) || x.columns.some((c) => matches(ex.filter, c.name)))
    const functions = (data?.functions ?? []).filter((f) => matches(ex.filter, f.name))
    const all = new Set<string>()
    for (const x of data?.tables ?? []) if (x.schema) all.add(x.schema)
    for (const f of data?.functions ?? []) if (f.schema) all.add(f.schema)
    return { tables, functions, schemas: [...all].sort((a, b) => a.localeCompare(b)) }
  }, [data, ex.filter])

  if (isLoading) return <Loading depth={depth} />
  if (isError) return <ErrorRow depth={depth} error={error} onRetry={() => void refetch()} />

  // One schema (or none reported): no extra level.
  if (schemas.length < 2) {
    if (ex.filter && tables.length === 0 && functions.length === 0) return <Empty depth={depth}>{t('table.noResults')}</Empty>
    return <Categories target={target} tables={tables} functions={functions} depth={depth} isProd={isProd} />
  }

  const shown = schemas.filter((s) => !ex.filter || tables.some((x) => x.schema === s) || functions.some((f) => f.schema === s))
  if (shown.length === 0) return <Empty depth={depth}>{t('table.noResults')}</Empty>
  return (
    <>
      {shown.map((schema) => (
        <SchemaNode
          key={schema}
          target={target}
          schema={schema}
          tables={tables.filter((x) => x.schema === schema)}
          functions={functions.filter((f) => f.schema === schema)}
          depth={depth}
          isProd={isProd}
        />
      ))}
    </>
  )
}

function SchemaNode({ target, schema, tables, functions, depth, isProd }: {
  target: DbTarget
  schema: string
  tables: SchemaTable[]
  functions: SchemaFunction[]
  depth: number
  isProd: boolean
}) {
  const ex = useExplorer()
  const key = `s:${scopeKey(target)}${SEP}${schema}`
  const open = ex.filter ? true : ex.expanded.has(key)
  return (
    <>
      <Row
        depth={depth}
        open={open}
        onToggle={() => ex.toggle(key)}
        icon={<FolderTree className="h-3.5 w-3.5 text-amber-400/70" />}
        label={<span className="font-mono">{schema}</span>}
        meta={tables.length + functions.length}
      />
      {open && <Categories target={target} schema={schema} tables={tables} functions={functions} depth={depth + 1} isProd={isProd} />}
    </>
  )
}

// ── Database ─────────────────────────────────────────────────────────────

function DatabaseNode({ conn, database, queries, depth, isProd }: { conn: Connection; database: string; queries: SavedQuery[]; depth: number; isProd: boolean }) {
  const canTasks = useAuthStore((s) => !!s.user?.isAdmin)
  const ex = useExplorer()
  const { t } = useI18n()
  const qc = useQueryClient()
  const target: DbTarget = { connectionId: conn.id, database }
  const key = `d:${scopeKey(target)}`
  const open = ex.isOpen(key) || (!!ex.filter && queries.some((q) => matches(ex.filter, q.name)))
  const current = useEditorStore((s) => s.activeConnectionId === conn.id && s.activeDatabase === database)
  const caps = driverCaps(conn.driver)
  const refresh = () => void qc.invalidateQueries({ queryKey: schemaQuery(conn.id, database).queryKey })
  const newQuery = () => useEditorStore.getState().openQueryOn(target)
  const drop = useTableDrop(target, caps.sync)
  const { data: looks } = useQuery(tableLooksQuery(conn.id))
  const look = looks?.find((l) => l.table === '' && l.database === database)
  const lookColor = isLookColor(look?.color) ? LOOK_HEX[look.color] : undefined
  const tint = current ? 'text-primary' : 'text-text-muted'
  const glyph = look?.icon
    ? <LookIcon name={look.icon} color={look.color} className={cn('h-3.5 w-3.5', !lookColor && tint)} />
    : <Database className={cn('h-3.5 w-3.5', !lookColor && tint)} style={lookColor ? { color: lookColor } : undefined} />

  return (
    <>
      <ContextMenu>
        <ContextMenuTrigger asChild>
          <div>
            <Row
              depth={depth}
              open={open}
              onToggle={() => ex.toggle(key)}
              drop={drop}
              icon={glyph}
              label={<span className={cn('font-mono', current && 'font-medium text-sidebar-foreground')}>{database}</span>}
              meta={conn.database === database ? <span className="rounded bg-sidebar-accent px-1 text-[9px] uppercase tracking-wide">{t('explorer.default')}</span> : undefined}
              actions={<>
                <RowAction label={t('explorer.newQuery')} onClick={newQuery}><SquareTerminal className="h-3 w-3" /></RowAction>
                <RowAction label={t('explorer.refresh')} onClick={refresh}><RefreshCw className="h-3 w-3" /></RowAction>
              </>}
            />
          </div>
        </ContextMenuTrigger>
        <ContextMenuContent className="w-52">
          <ContextMenuItem className="gap-2 text-xs" onClick={newQuery}>
            <SquareTerminal className="h-3.5 w-3.5" />
            {t('explorer.newQuery')}
          </ContextMenuItem>
          {supportsQueryBuilder(conn.driver) && (
            <ContextMenuItem className="gap-2 text-xs" onClick={() => openQueryBuilder(target)}>
              <Workflow className="h-3.5 w-3.5" />
              {t('qb.menu')}
            </ContextMenuItem>
          )}
          {ex.overview && (
            <ContextMenuItem className="gap-2 text-xs" onClick={() => ex.overview?.(target)}>
              <LayoutDashboard className="h-3.5 w-3.5" />
              {t('overview.open')}
            </ContextMenuItem>
          )}
          {(caps.structureEditor || caps.importWizard) && <ContextMenuSeparator />}
          {caps.structureEditor && (
            <ContextMenuItem className="gap-2 text-xs" onClick={() => ex.openStructure(target, { name: '', type: 'table', columns: [] })}>
              <Plus className="h-3.5 w-3.5" />
              {t('table.newTable')}
            </ContextMenuItem>
          )}
          {caps.importWizard && (
            <ContextMenuItem className="gap-2 text-xs" onClick={() => ex.importWizard(target)}>
              <FileUp className="h-3.5 w-3.5" />
              {t('import.title')}
            </ContextMenuItem>
          )}
          <ContextMenuSeparator />
          {canCompare(conn.driver) && <CompareMenu source={target} />}
          {canTasks && (
            <ContextMenuItem className="gap-2 text-xs" onClick={() => openTasks({ connectionId: conn.id, database })}>
              <CalendarClock className="h-3.5 w-3.5" />
              {t('tasks.scheduleBackup')}
            </ContextMenuItem>
          )}
          <ContextMenuSeparator />
          <ContextMenuItem className="gap-2 text-xs" onClick={refresh}>
            <RefreshCw className="h-3.5 w-3.5" />
            {t('explorer.refresh')}
          </ContextMenuItem>
          <ContextMenuItem className="gap-2 text-xs" onClick={() => void navigator.clipboard?.writeText(database)}>
            <FileCode2 className="h-3.5 w-3.5" />
            {t('explorer.copyName')}
          </ContextMenuItem>
          {ex.canManage(conn) && (
            <ContextMenuItem className="gap-2 text-xs" onClick={() => ex.editDatabase(conn, database, look)}>
              <Pencil className="h-3.5 w-3.5" />
              {t('db.edit')}
            </ContextMenuItem>
          )}
          {caps.createDatabase && ex.canManage(conn) && conn.database !== database && (<>
            <ContextMenuSeparator />
            <ContextMenuItem className="gap-2 text-xs text-destructive focus:text-destructive" onClick={() => ex.dropDatabase(conn, database)}>
              <Trash2 className="h-3.5 w-3.5" />
              {t('db.drop')}
            </ContextMenuItem>
          </>)}
        </ContextMenuContent>
      </ContextMenu>
      {open && (<>
        <ScopeContent target={target} depth={depth + 1} isProd={isProd} />
        {queries.length > 0 && <QueriesNode conn={conn} database={database} queries={queries} depth={depth + 1} />}
      </>)}
    </>
  )
}

function DatabaseList({ conn, queries, depth, isProd }: { conn: Connection; queries: SavedQuery[]; depth: number; isProd: boolean }) {
  const ex = useExplorer()
  const { t } = useI18n()
  const { data, isLoading, isError, refetch } = useQuery({
    queryKey: ['databases', conn.id],
    queryFn: () => connectionsApi.databases(conn.id),
    staleTime: 60 * 1000,
    retry: 1,
  })
  if (isLoading) return <Loading depth={depth} />
  // A user without the right to list databases still browses the connection's own.
  if (isError || !data?.databases.length) {
    return (
      <>
        {isError && (
          <div className="flex items-center gap-1 py-0.5 text-[11px] text-text-muted" style={{ paddingLeft: 24 + depth * 12 }}>
            {t('explorer.databasesUnavailable')}
            <button onClick={() => void refetch()} className="underline hover:text-foreground">{t('common.retry')}</button>
          </div>
        )}
        <ScopeContent target={{ connectionId: conn.id, database: null }} depth={depth} isProd={isProd} />
        {queries.length > 0 && <QueriesNode conn={conn} database={null} queries={queries} depth={depth} />}
      </>
    )
  }
  const pinned = conn.database
  const list = [...data.databases].sort((a, b) => (a === pinned ? -1 : b === pinned ? 1 : a.localeCompare(b)))
  // A query saved without a database runs on the connection's own: it is filed there.
  const byDb = new Map<string, SavedQuery[]>()
  const elsewhere: SavedQuery[] = []
  for (const q of queries) {
    const db = q.database ?? pinned
    if (db && list.includes(db)) byDb.set(db, [...(byDb.get(db) ?? []), q])
    else elsewhere.push(q)
  }
  const shown = ex.filter
    ? list.filter((db) => matches(ex.filter, db) || ex.deep?.databases.has(`${conn.id}${SEP}${db}`) || byDb.get(db)?.some((q) => matches(ex.filter, q.name)))
    : list
  return (
    <>
      {shown.map((db) => <DatabaseNode key={db} conn={conn} database={db} queries={byDb.get(db) ?? []} depth={depth} isProd={isProd} />)}
      {elsewhere.length > 0 && <QueriesNode conn={conn} database={null} queries={elsewhere} depth={depth} />}
    </>
  )
}

// ── Saved queries of a connection ───────────────────────────────────────

/** `conn` null: the queries saved without a connection, at the root. */
function QueriesNode({ conn, database, queries, depth }: { conn: Connection | null; database: string | null; queries: SavedQuery[]; depth: number }) {
  const ex = useExplorer()
  const { t } = useI18n()
  const key = database ? `q:${conn?.id ?? ''}${SEP}${database}` : `q:${conn?.id ?? ''}`
  const shown = queries.filter((q) => matches(ex.filter, q.name))
  const open = ex.filter ? shown.length > 0 : ex.expanded.has(key)
  const activeSaved = useEditorStore((s) => s.tabs.find((x) => x.id === s.activeTabId)?.savedQueryId ?? null)
  if (ex.filter && shown.length === 0) return null

  const openSaved = (q: SavedQuery) =>
    useEditorStore.getState().openQuery(q.sql, q.name, q.id, q.collaborative || false, conn ? { connectionId: conn.id, database: q.database ?? null } : undefined)

  return (
    <>
      <Row
        depth={depth}
        open={open}
        onToggle={() => ex.toggle(key)}
        icon={<FileCode2 className="h-3.5 w-3.5 text-emerald-400/70" />}
        label={<span className="font-medium">{t('explorer.queries')}</span>}
        meta={shown.length}
      />
      {open && shown.map((q) => (
        <ContextMenu key={q.id}>
          <ContextMenuTrigger asChild>
            <div>
              <Row
                depth={depth + 1}
                onClick={() => openSaved(q)}
                onAuxOpen={() => openSaved(q)}
                icon={<FileCode2 className="h-3.5 w-3.5 text-emerald-400/60" />}
                label={q.name}
                title={q.description || q.sql.slice(0, 200)}
                active={activeSaved === q.id}
                meta={q.collaborative ? <UserPlus className="h-2.5 w-2.5" /> : q.shared ? <Share2 className="h-2.5 w-2.5" /> : undefined}
              />
            </div>
          </ContextMenuTrigger>
          <ContextMenuContent className="w-48">
            <ContextMenuItem className="gap-2 text-xs" onClick={() => openSaved(q)}>
              <FileCode2 className="h-3.5 w-3.5" />
              {t('sq.open')}
            </ContextMenuItem>
            <ContextMenuItem className="gap-2 text-xs" onClick={() => ex.queryAction('rename', q)}>
              <Pencil className="h-3.5 w-3.5" />
              {t('sq.rename')}
            </ContextMenuItem>
            <ContextMenuItem className="gap-2 text-xs" onClick={() => ex.queryAction('duplicate', q)}>
              <Copy className="h-3.5 w-3.5" />
              {t('sq.duplicate')}
            </ContextMenuItem>
            <ContextMenuSeparator />
            <ContextMenuItem className="gap-2 text-xs" onClick={() => ex.queryAction('timeline', q)}>
              <History className="h-3.5 w-3.5" />
              {t('sq.timeline')}
            </ContextMenuItem>
            {q.createdBy === ex.userId && (
              <ContextMenuItem className="gap-2 text-xs" onClick={() => ex.queryAction('share', q)}>
                <Share2 className="h-3.5 w-3.5" />
                {t('sq.share')}
              </ContextMenuItem>
            )}
            <ContextMenuSeparator />
            <ContextMenuItem className="gap-2 text-xs text-destructive focus:text-destructive" onClick={() => ex.queryAction('delete', q)}>
              <Trash2 className="h-3.5 w-3.5" />
              {t('sq.delete')}
            </ContextMenuItem>
          </ContextMenuContent>
        </ContextMenu>
      ))}
    </>
  )
}

// ── Connection ───────────────────────────────────────────────────────────

/** Some of the connection's schema/database calls failed and none succeeded. */
function useConnectionFailed(id: string): boolean {
  const qc = useQueryClient()
  const cache = qc.getQueryCache()
  const read = () => {
    const mine = cache.findAll({ predicate: (q) => (q.queryKey[0] === 'schema' || q.queryKey[0] === 'databases') && q.queryKey[1] === id })
    return mine.some((q) => q.state.status === 'error') && !mine.some((q) => q.state.status === 'success')
  }
  return useSyncExternalStore((cb) => cache.subscribe(cb), read)
}

function ConnectionNode({ conn, queries, canManage, depth }: { conn: Connection; queries: SavedQuery[]; canManage: boolean; depth: number }) {
  const canTasks = useAuthStore((s) => !!s.user?.isAdmin)
  const canCreateConnection = useCan('create_connections')
  const ex = useExplorer()
  const { t } = useI18n()
  const qc = useQueryClient()
  const key = `c:${conn.id}`
  const open = ex.isOpen(key)
  const isActive = useEditorStore((s) => s.activeConnectionId === conn.id)
  const isProd = conn.environment?.toLowerCase() === 'prod'
  const caps = driverCaps(conn.driver)
  const withDatabases = hasDatabaseLevel(conn)
  const refresh = () => {
    void qc.invalidateQueries({ queryKey: ['databases', conn.id] })
    void qc.invalidateQueries({ queryKey: ['schema', conn.id] })
  }
  const newQuery = () => {
    const st = useEditorStore.getState()
    st.openQueryOn({ connectionId: conn.id, database: st.activeConnectionId === conn.id ? st.activeDatabase : null })
  }
  // Without a database level, the connection itself takes the tables; otherwise it opens to show its databases.
  const drop = useTableDrop(
    { connectionId: conn.id, database: null },
    caps.sync,
    () => { if (!ex.expanded.has(key)) ex.toggle(key) },
  )
  const dropHere = withDatabases ? drop && { ...drop, over: false, onDragOver: () => {}, onDrop: drop.onDragLeave } : drop
  const host = conn.driver === 'sqlite' ? conn.filePath : conn.host
  const failed = useConnectionFailed(conn.id)
  const status = failed ? 'failed' : conn.readOnly ? 'readonly' : null

  return (
    <div role="group" className="mb-0.5">
      <ContextMenu>
        <ContextMenuTrigger asChild>
          <div>
            <Row
              depth={depth}
              open={open}
              onToggle={() => ex.toggle(key)}
              drop={dropHere}
              draggable
              onDragStart={(e) => startItemDrag(e, { kind: 'conn', id: conn.id })}
              icon={<ConnectionGlyph conn={conn} status={status} statusTitle={status ? t(failed ? 'conn.statusFailed' : 'conn.statusReadOnly') : undefined} className="flex scale-[0.8] items-center" />}
              label={
                <span className="flex min-w-0 items-center gap-1.5">
                  <span className={cn('truncate', isActive ? 'font-semibold text-sidebar-foreground' : 'font-medium')}>{conn.name}</span>
                </span>
              }
              title={[conn.name, conn.environment && `[${conn.environment}]`, conn.database ? `${conn.database}@${host ?? ''}` : host].filter(Boolean).join(' ')}
              className="h-7"
              actions={<>
                {!withDatabases && <RowAction label={t('explorer.newQuery')} onClick={newQuery}><SquareTerminal className="h-3 w-3" /></RowAction>}
                <RowAction label={t('explorer.refresh')} onClick={refresh}><RefreshCw className="h-3 w-3" /></RowAction>
              </>}
            />
          </div>
        </ContextMenuTrigger>
        <ContextMenuContent className="w-52">
          {!withDatabases && (
            <ContextMenuItem className="gap-2 text-xs" onClick={newQuery}>
              <SquareTerminal className="h-3.5 w-3.5" />
              {t('explorer.newQuery')}
            </ContextMenuItem>
          )}
          {!withDatabases && supportsQueryBuilder(conn.driver) && (
            <ContextMenuItem className="gap-2 text-xs" onClick={() => openQueryBuilder({ connectionId: conn.id, database: null })}>
              <Workflow className="h-3.5 w-3.5" />
              {t('qb.menu')}
            </ContextMenuItem>
          )}
          {!withDatabases && ex.overview && (
            <ContextMenuItem className="gap-2 text-xs" onClick={() => ex.overview?.({ connectionId: conn.id, database: null })}>
              <LayoutDashboard className="h-3.5 w-3.5" />
              {t('overview.open')}
            </ContextMenuItem>
          )}
          {withDatabases && caps.createDatabase && (
            <ContextMenuItem className="gap-2 text-xs" onClick={() => ex.createDatabase(conn)}>
              <Plus className="h-3.5 w-3.5" />
              {t('db.createTooltip')}
            </ContextMenuItem>
          )}
          {!withDatabases && caps.importWizard && (<>
            <ContextMenuSeparator />
            <ContextMenuItem className="gap-2 text-xs" onClick={() => ex.importWizard({ connectionId: conn.id, database: null })}>
              <FileUp className="h-3.5 w-3.5" />
              {t('import.title')}
            </ContextMenuItem>
          </>)}
          <ContextMenuSeparator />
          {canCompare(conn.driver) && <CompareMenu source={{ connectionId: conn.id, database: null }} />}
          {canTasks && (
            <ContextMenuItem className="gap-2 text-xs" onClick={() => openTasks({ connectionId: conn.id, database: null })}>
              <CalendarClock className="h-3.5 w-3.5" />
              {t('tasks.scheduleBackup')}
            </ContextMenuItem>
          )}
          <ContextMenuSeparator />
          <ContextMenuItem className="gap-2 text-xs" onClick={refresh}>
            <RefreshCw className="h-3.5 w-3.5" />
            {t('explorer.refresh')}
          </ContextMenuItem>
          <MoveToMenu current={ex.folderOf(conn.id)} rootDisabled={!canLeaveFolder(ex, conn.id)} onMove={(f) => ex.moveConnection(conn.id, f)} />
          {canManage && (<>
            <ContextMenuSeparator />
            <ContextMenuItem className="gap-2 text-xs" onClick={() => ex.editConnection(conn)}>
              <Pencil className="h-3.5 w-3.5" />
              {t('explorer.editConnection')}
            </ContextMenuItem>
            {canCreateConnection && (
              <ContextMenuItem className="gap-2 text-xs" onClick={() => ex.duplicateConnection(conn)}>
                <Copy className="h-3.5 w-3.5" />
                {t('conn.duplicate')}
              </ContextMenuItem>
            )}
            <ContextMenuSeparator />
            <ContextMenuItem className="gap-2 text-xs text-destructive focus:text-destructive" onClick={() => ex.deleteConnection(conn)}>
              <Trash2 className="h-3.5 w-3.5" />
              {t('conn.delete')}
            </ContextMenuItem>
          </>)}
        </ContextMenuContent>
      </ContextMenu>
      {open && (<>
        {withDatabases
          ? <DatabaseList conn={conn} queries={queries} depth={depth + 1} isProd={isProd} />
          : (<>
            <ScopeContent target={{ connectionId: conn.id, database: null }} depth={depth + 1} isProd={isProd} />
            {queries.length > 0 && <QueriesNode conn={conn} database={null} queries={queries} depth={depth + 1} />}
          </>)}
      </>)}
    </div>
  )
}

// ── API collections ─────────────────────────────────────────────────────

function ApiRequestRow({ conn, request, detail, canWrite, depth }: { conn: Connection; request: ApiRequest; detail: CollectionDetail | undefined; canWrite: boolean; depth: number }) {
  const { t } = useI18n()
  const qc = useQueryClient()
  const active = useEditorStore((s) => {
    const tab = s.tabs.find((x) => x.id === s.activeTabId)
    return tab?.api?.collectionId === conn.id && tab.api.requestId === request.id
  })
  const open = () => openRequest(conn.id, request)
  return (
    <ContextMenu>
      <ContextMenuTrigger asChild>
        <div>
          <Row
            depth={depth}
            onClick={open}
            active={active}
            icon={<MethodBadge method={request.spec.method} className="w-auto text-[8px]" />}
            label={request.name}
            title={`${request.spec.method} ${request.spec.url}`}
          />
        </div>
      </ContextMenuTrigger>
      <ContextMenuContent className="w-52">
        <ContextMenuItem className="gap-2 text-xs" onClick={open}><FileCode2 className="h-3.5 w-3.5" />{t('api.menu.open')}</ContextMenuItem>
        <ContextMenuItem className="gap-2 text-xs" onClick={() => void copyRequestAsCurl(detail, conn.id, request, t('api.curlCopied'))}><SquareTerminal className="h-3.5 w-3.5" />{t('api.copyCurl')}</ContextMenuItem>
        {canWrite && (<>
          <ContextMenuSeparator />
          <ContextMenuItem className="gap-2 text-xs" onClick={() => openApiDialog({ kind: 'name', title: t('api.menu.renameRequest'), value: request.name, onSubmit: (name) => renameRequest(qc, conn.id, request, name) })}>
            <Pencil className="h-3.5 w-3.5" />{t('api.rename')}
          </ContextMenuItem>
          <ContextMenuItem className="gap-2 text-xs" onClick={() => void duplicateRequest(qc, conn.id, request, t('api.copyName', { name: request.name }))}>
            <Copy className="h-3.5 w-3.5" />{t('api.duplicate')}
          </ContextMenuItem>
          <ContextMenuSeparator />
          <ContextMenuItem
            className="gap-2 text-xs text-destructive focus:text-destructive"
            onClick={() => openApiDialog({ kind: 'confirm', title: t('api.menu.deleteRequest'), message: t('api.menu.deleteRequestConfirm', { name: request.name }), onConfirm: () => removeRequest(qc, conn.id, request) })}
          >
            <Trash2 className="h-3.5 w-3.5" />{t('common.delete')}
          </ContextMenuItem>
        </>)}
      </ContextMenuContent>
    </ContextMenu>
  )
}

function ApiFolderNode({ conn, folder, detail, canWrite, depth, all }: { conn: Connection; folder: ApiFolder; detail: CollectionDetail; canWrite: boolean; depth: number; all: boolean }) {
  const ex = useExplorer()
  const { t } = useI18n()
  const qc = useQueryClient()
  const key = `af:${folder.id}`
  const open = ex.isOpen(key)
  const { folders, requests } = childrenOf(detail, folder.id)
  return (
    <div role="group">
      <ContextMenu>
        <ContextMenuTrigger asChild>
          <div>
            <Row
              depth={depth}
              open={open}
              onToggle={() => ex.toggle(key)}
              icon={open ? <FolderOpen className="h-3.5 w-3.5 text-text-muted" /> : <Folder className="h-3.5 w-3.5 text-text-muted" />}
              label={folder.name}
              meta={folders.length + requests.length || undefined}
              actions={canWrite ? <RowAction label={t('api.menu.newRequest')} onClick={() => newRequestDraft(conn.id, folder.id, t('api.newRequest'))}><Plus className="h-3 w-3" /></RowAction> : undefined}
            />
          </div>
        </ContextMenuTrigger>
        <ContextMenuContent className="w-52">
          {canWrite && (<>
            <ContextMenuItem className="gap-2 text-xs" onClick={() => newRequestDraft(conn.id, folder.id, t('api.newRequest'))}><Plus className="h-3.5 w-3.5" />{t('api.menu.newRequest')}</ContextMenuItem>
            <ContextMenuItem className="gap-2 text-xs" onClick={() => openApiDialog({ kind: 'name', title: t('api.menu.newFolder'), value: '', onSubmit: async (name) => { await newApiFolder(qc, conn.id, folder.id, name); ex.toggle(key) } })}>
              <FolderPlus className="h-3.5 w-3.5" />{t('api.menu.newSubFolder')}
            </ContextMenuItem>
            <ContextMenuSeparator />
          </>)}
          <ContextMenuItem className="gap-2 text-xs" onClick={() => openApiDialog({ kind: 'scope', collectionId: conn.id, folderId: folder.id })}><Settings2 className="h-3.5 w-3.5" />{t('api.menu.folderSettings')}</ContextMenuItem>
          <ContextMenuItem className="gap-2 text-xs" onClick={() => openApiDialog({ kind: 'runner', collectionId: conn.id, folderId: folder.id })}><Play className="h-3.5 w-3.5" />{t('api.menu.runFolder')}</ContextMenuItem>
          {canWrite && (<>
            <ContextMenuSeparator />
            <ContextMenuItem className="gap-2 text-xs" onClick={() => openApiDialog({ kind: 'name', title: t('api.menu.renameFolder'), value: folder.name, onSubmit: (name) => renameFolder(qc, conn.id, folder.id, name) })}>
              <Pencil className="h-3.5 w-3.5" />{t('api.rename')}
            </ContextMenuItem>
            <ContextMenuItem
              className="gap-2 text-xs text-destructive focus:text-destructive"
              onClick={() => openApiDialog({ kind: 'confirm', title: t('api.menu.deleteFolder'), message: t('api.menu.deleteFolderConfirm', { name: folder.name }), onConfirm: () => removeApiFolder(qc, conn.id, folder.id) })}
            >
              <Trash2 className="h-3.5 w-3.5" />{t('common.delete')}
            </ContextMenuItem>
          </>)}
        </ContextMenuContent>
      </ContextMenu>
      {open && <ApiTreeContents conn={conn} detail={detail} parent={folder.id} canWrite={canWrite} depth={depth + 1} all={all} />}
    </div>
  )
}

/** `all`: a folder found by its name shows all it holds. */
function ApiTreeContents({ conn, detail, parent, canWrite, depth, all = false }: { conn: Connection; detail: CollectionDetail; parent: string | null; canWrite: boolean; depth: number; all?: boolean }) {
  const ex = useExplorer()
  const { t } = useI18n()
  const children = childrenOf(detail, parent)
  const searching = !!ex.deep && !all
  const folders = searching ? children.folders.filter((f) => ex.deep!.apiFolders.has(f.id)) : children.folders
  const requests = searching ? children.requests.filter((r) => ex.deep!.requests.has(r.id)) : children.requests
  if (!folders.length && !requests.length) {
    if (searching) return <Empty depth={depth}>{t('table.noResults')}</Empty>
    return <Empty depth={depth}>{parent ? t('folders.empty') : t('api.emptyCollection')}</Empty>
  }
  return (
    <>
      {folders.map((f) => <ApiFolderNode key={f.id} conn={conn} folder={f} detail={detail} canWrite={canWrite} depth={depth} all={all || (!!ex.filter && matches(ex.filter, f.name))} />)}
      {requests.map((r) => <ApiRequestRow key={r.id} conn={conn} request={r} detail={detail} canWrite={canWrite} depth={depth} />)}
    </>
  )
}

function ApiCollectionNode({ conn, canManage, depth }: { conn: Connection; canManage: boolean; depth: number }) {
  const canCreateConnection = useCan('create_connections')
  const ex = useExplorer()
  const { t } = useI18n()
  const qc = useQueryClient()
  const key = `c:${conn.id}`
  const open = ex.isOpen(key)
  const { data: detail, isLoading, error, refetch } = useCollection(conn.id, open)
  const canWrite = detail ? detail.access === 'write' : !conn.readOnly
  const isActive = useEditorStore((s) => s.tabs.find((x) => x.id === s.activeTabId)?.api?.collectionId === conn.id)
  const refresh = () => { void qc.invalidateQueries({ queryKey: ['api-collection', conn.id] }) }
  const newRequest = () => { if (!open) ex.toggle(key); newRequestDraft(conn.id, null, t('api.newRequest')) }
  const newFolder = () => openApiDialog({ kind: 'name', title: t('api.menu.newFolder'), value: '', onSubmit: async (name) => { await newApiFolder(qc, conn.id, null, name); if (!ex.expanded.has(key)) ex.toggle(key) } })

  return (
    <div role="group" className="mb-0.5">
      <ContextMenu>
        <ContextMenuTrigger asChild>
          <div>
            <Row
              depth={depth}
              open={open}
              onToggle={() => ex.toggle(key)}
              draggable
              onDragStart={(e) => startItemDrag(e, { kind: 'conn', id: conn.id })}
              icon={<ConnectionGlyph conn={conn} status={conn.readOnly ? 'readonly' : null} statusTitle={conn.readOnly ? t('conn.statusReadOnly') : undefined} className="flex scale-[0.8] items-center" />}
              label={<span className={cn('truncate', isActive ? 'font-semibold text-sidebar-foreground' : 'font-medium')}>{conn.name}</span>}
              title={[conn.name, conn.environment && `[${conn.environment}]`, conn.host].filter(Boolean).join(' ')}
              className="h-7"
              actions={<>
                {canWrite && <RowAction label={t('api.menu.newRequest')} onClick={newRequest}><Plus className="h-3 w-3" /></RowAction>}
                <RowAction label={t('explorer.refresh')} onClick={refresh}><RefreshCw className="h-3 w-3" /></RowAction>
              </>}
            />
          </div>
        </ContextMenuTrigger>
        <ContextMenuContent className="w-56">
          {canWrite && (<>
            <ContextMenuItem className="gap-2 text-xs" onClick={newRequest}><Plus className="h-3.5 w-3.5" />{t('api.menu.newRequest')}</ContextMenuItem>
            <ContextMenuItem className="gap-2 text-xs" onClick={newFolder}><FolderPlus className="h-3.5 w-3.5" />{t('api.menu.newFolder')}</ContextMenuItem>
            <ContextMenuSeparator />
          </>)}
          <ContextMenuItem className="gap-2 text-xs" onClick={() => openApiDialog({ kind: 'environments', collectionId: conn.id })}><Layers className="h-3.5 w-3.5" />{t('api.menu.environments')}</ContextMenuItem>
          <ContextMenuItem className="gap-2 text-xs" onClick={() => openApiDialog({ kind: 'datasets', collectionId: conn.id })}><Table2 className="h-3.5 w-3.5" />{t('api.menu.datasets')}</ContextMenuItem>
          <ContextMenuItem className="gap-2 text-xs" onClick={() => openApiDialog({ kind: 'scope', collectionId: conn.id, folderId: null })}><Settings2 className="h-3.5 w-3.5" />{t('api.menu.collectionSettings')}</ContextMenuItem>
          <ContextMenuItem className="gap-2 text-xs" onClick={() => openApiDialog({ kind: 'runner', collectionId: conn.id, folderId: null })}><Play className="h-3.5 w-3.5" />{t('api.menu.runCollection')}</ContextMenuItem>
          <ContextMenuItem className="gap-2 text-xs" onClick={() => openApiDialog({ kind: 'history', collectionId: conn.id })}><History className="h-3.5 w-3.5" />{t('api.menu.history')}</ContextMenuItem>
          <ContextMenuSeparator />
          {canWrite && (
            <ContextMenuItem className="gap-2 text-xs" onClick={() => openApiDialog({ kind: 'import', collectionId: conn.id })}><Upload className="h-3.5 w-3.5" />{t('api.menu.importInto')}</ContextMenuItem>
          )}
          {canWrite && (
            <ContextMenuItem className="gap-2 text-xs" onClick={() => openApiDialog({ kind: 'openapiSync', collectionId: conn.id })}><RefreshCcw className="h-3.5 w-3.5" />{t('api.menu.syncOpenApi')}</ContextMenuItem>
          )}
          <ContextMenuSub>
            <ContextMenuSubTrigger className="gap-2 text-xs"><Download className="h-3.5 w-3.5" />{t('api.menu.export')}</ContextMenuSubTrigger>
            <ContextMenuSubContent className="w-44">
              <ContextMenuItem className="text-xs" onClick={() => void exportCollection(qc, conn.id, 'postman')}>Postman (v2.1)</ContextMenuItem>
              <ContextMenuItem className="text-xs" onClick={() => void exportCollection(qc, conn.id, 'bruno')}>Bruno (JSON)</ContextMenuItem>
              <ContextMenuItem className="text-xs" onClick={() => void exportCollection(qc, conn.id, 'openapi-json')}>OpenAPI 3 (JSON)</ContextMenuItem>
              <ContextMenuItem className="text-xs" onClick={() => void exportCollection(qc, conn.id, 'openapi-yaml')}>OpenAPI 3 (YAML)</ContextMenuItem>
            </ContextMenuSubContent>
          </ContextMenuSub>
          <ContextMenuItem className="gap-2 text-xs" onClick={() => openApiDialog({ kind: 'docs', collectionId: conn.id })}><BookOpen className="h-3.5 w-3.5" />{t('api.menu.generateDocs')}</ContextMenuItem>
          <ContextMenuSeparator />
          <ContextMenuItem className="gap-2 text-xs" onClick={refresh}><RefreshCw className="h-3.5 w-3.5" />{t('explorer.refresh')}</ContextMenuItem>
          <MoveToMenu current={ex.folderOf(conn.id)} rootDisabled={!canLeaveFolder(ex, conn.id)} onMove={(f) => ex.moveConnection(conn.id, f)} />
          {canManage && (<>
            <ContextMenuSeparator />
            <ContextMenuItem className="gap-2 text-xs" onClick={() => ex.editConnection(conn)}><Pencil className="h-3.5 w-3.5" />{t('api.menu.editCollection')}</ContextMenuItem>
            {canCreateConnection && (
              <ContextMenuItem className="gap-2 text-xs" onClick={() => ex.duplicateConnection(conn)}><Copy className="h-3.5 w-3.5" />{t('conn.duplicate')}</ContextMenuItem>
            )}
            <ContextMenuSeparator />
            <ContextMenuItem className="gap-2 text-xs text-destructive focus:text-destructive" onClick={() => ex.deleteConnection(conn)}><Trash2 className="h-3.5 w-3.5" />{t('api.menu.deleteCollection')}</ContextMenuItem>
          </>)}
        </ContextMenuContent>
      </ContextMenu>
      {open && (
        isLoading ? <Loading depth={depth + 1} />
          : error ? <ErrorRow depth={depth + 1} error={error} onRetry={() => void refetch()} />
          : detail ? <ApiTreeContents conn={conn} detail={detail} parent={null} canWrite={canWrite} depth={depth + 1} />
          : null
      )}
    </div>
  )
}

// ── Folders ──────────────────────────────────────────────────────────────

const ITEM_MIME = 'application/x-dblumi-item'

/** The connection or folder being dragged: `dataTransfer` cannot be read before the drop. */
let draggedItem: { kind: 'conn' | 'folder'; id: string } | null = null

function startItemDrag(e: React.DragEvent, item: { kind: 'conn' | 'folder'; id: string }) {
  draggedItem = item
  e.dataTransfer.setData(ITEM_MIME, item.id)
  e.dataTransfer.effectAllowed = 'move'
}

/** A shared folder is kept by those who manage connections; one's own, by oneself. */
function canEditFolder(ex: ExplorerCtx, folder: ConnectionFolder): boolean {
  return !folder.shared || ex.canShareFolders
}

/**
 * Whether a connection can go back to the root: out of a shared folder, only
 * those who keep them can take it (for the others, their own filing goes and
 * the shared one shows again).
 */
function canLeaveFolder(ex: ExplorerCtx, connectionId: string): boolean {
  const current = ex.folders.find((f) => f.id === ex.folderOf(connectionId))
  return !current || canEditFolder(ex, current)
}

function isWithin(tree: FolderTree, folderId: string | null, ancestorId: string): boolean {
  for (let f = folderId; f; f = tree.parent.get(f) ?? null) if (f === ancestorId) return true
  return false
}

/**
 * A folder (or the root, `null`) takes the connections and folders dropped on it
 * — anywhere on its rows, the innermost folder winning. `onHover`: a collapsed
 * folder opens after a moment.
 */
function useItemDrop(folderId: string | null, onHover?: () => void) {
  const ex = useExplorer()
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null)
  const clear = () => { if (timer.current) clearTimeout(timer.current); timer.current = null }
  useEffect(() => clear, [])
  const key = folderId ?? ''
  const accepts = () => {
    const d = draggedItem
    if (!d) return false
    const target = folderId ? ex.folders.find((f) => f.id === folderId) : undefined
    if (target && !canEditFolder(ex, target)) return false
    if (d.kind === 'conn') return ex.folderOf(d.id) !== folderId
    const moved = ex.folders.find((f) => f.id === d.id)
    if (target && moved && target.shared !== moved.shared) return false
    return (ex.tree.parent.get(d.id) ?? null) !== folderId && !isWithin(ex.tree, folderId, d.id)
  }
  return {
    onDragEnter: (e: React.DragEvent) => {
      if (!draggedItem) return
      e.stopPropagation()
      if (!accepts()) return
      e.preventDefault()
      if (onHover && !timer.current) timer.current = setTimeout(onHover, 700)
    },
    onDragOver: (e: React.DragEvent) => {
      if (!draggedItem) return
      e.stopPropagation()
      if (!accepts()) { ex.setDropOver(null); return }
      e.preventDefault()
      e.dataTransfer.dropEffect = 'move'
      ex.setDropOver(key)
    },
    onDragLeave: (e: React.DragEvent) => {
      if (e.currentTarget.contains(e.relatedTarget as Node | null)) return
      clear()
      if (ex.dropOver === key) ex.setDropOver(null)
    },
    onDrop: (e: React.DragEvent) => {
      clear()
      const d = draggedItem
      if (!d) return
      e.stopPropagation()
      ex.setDropOver(null)
      if (!accepts()) return
      e.preventDefault()
      draggedItem = null
      if (d.kind === 'conn') ex.moveConnection(d.id, folderId)
      else ex.moveFolder(d.id, folderId)
    },
  }
}

/** The root takes what is dropped outside any folder (it renders outside the context, hence `ex`). */
function useRootDrop(ex: ExplorerCtx) {
  const accepts = () => {
    const d = draggedItem
    if (!d) return false
    return d.kind === 'conn' ? ex.folderOf(d.id) !== null && canLeaveFolder(ex, d.id) : (ex.tree.parent.get(d.id) ?? null) !== null
  }
  return {
    onDragOver: (e: React.DragEvent) => {
      if (!draggedItem) return
      if (!accepts()) { ex.setDropOver(null); return }
      e.preventDefault()
      e.dataTransfer.dropEffect = 'move'
      ex.setDropOver('')
    },
    onDragLeave: (e: React.DragEvent) => {
      if (e.currentTarget.contains(e.relatedTarget as Node | null)) return
      ex.setDropOver(null)
    },
    onDrop: (e: React.DragEvent) => {
      const d = draggedItem
      ex.setDropOver(null)
      if (!d || !accepts()) return
      e.preventDefault()
      draggedItem = null
      if (d.kind === 'conn') ex.moveConnection(d.id, null)
      else ex.moveFolder(d.id, null)
    },
  }
}

function BarAction({ label, onClick, children }: { label: string; onClick: () => void; children: ReactNode }) {
  return (
    <Tooltip>
      <TooltipTrigger asChild>
        <button
          type="button"
          aria-label={label}
          onClick={onClick}
          className="flex h-8 w-8 flex-shrink-0 items-center justify-center rounded-md text-text-muted hover:bg-sidebar-accent hover:text-foreground"
        >
          {children}
        </button>
      </TooltipTrigger>
      <TooltipContent side="bottom">{label}</TooltipContent>
    </Tooltip>
  )
}

function FolderGlyph({ folder, open }: { folder: Pick<ConnectionFolder, 'icon' | 'color'>; open?: boolean }) {
  if (folder.icon) return <LookIcon name={folder.icon} color={folder.color} className="size-3.5" />
  const Icon = open ? FolderOpen : Folder
  return (
    <Icon
      className={cn('h-3.5 w-3.5', !isLookColor(folder.color) && 'text-text-muted')}
      style={isLookColor(folder.color) ? { color: LOOK_HEX[folder.color] } : undefined}
    />
  )
}

/**
 * Where a connection or a folder can go: the root, or a folder one may fill
 * (not `exclude` nor inside it; for a folder, `shared` keeps to its own kind).
 */
function MoveToMenu({ current, onMove, exclude, shared, rootDisabled }: {
  current: string | null
  onMove: (folderId: string | null) => void
  exclude?: string
  shared?: boolean
  rootDisabled?: boolean
}) {
  const ex = useExplorer()
  const { t } = useI18n()
  const items: { folder: ConnectionFolder; depth: number }[] = []
  const walk = (parent: string, depth: number) => {
    for (const f of ex.tree.sub.get(parent) ?? []) {
      if (f.id === exclude || !canEditFolder(ex, f) || (shared !== undefined && f.shared !== shared)) continue
      items.push({ folder: f, depth })
      walk(f.id, depth + 1)
    }
  }
  walk('', 0)
  if (items.length === 0 && current === null) return null
  return (
    <ContextMenuSub>
      <ContextMenuSubTrigger className="gap-2 text-xs">
        <Folder className="h-3.5 w-3.5" />
        {t('folders.moveTo')}
      </ContextMenuSubTrigger>
      <ContextMenuSubContent className="max-h-80 w-52 overflow-y-auto">
        <ContextMenuItem className="gap-2 text-xs" disabled={current === null || !!rootDisabled} onClick={() => onMove(null)}>
          <span className="flex h-3.5 w-3.5 items-center justify-center">{current === null && <Check className="h-3 w-3" />}</span>
          {t('folders.root')}
        </ContextMenuItem>
        {items.map(({ folder, depth }) => (
          <ContextMenuItem
            key={folder.id}
            className="gap-2 text-xs"
            disabled={current === folder.id}
            onClick={() => onMove(folder.id)}
            style={{ paddingLeft: 8 + depth * 12 }}
          >
            <FolderGlyph folder={folder} />
            <span className="truncate">{folder.name}</span>
            {current === folder.id && <Check className="ml-auto h-3 w-3" />}
          </ContextMenuItem>
        ))}
      </ContextMenuSubContent>
    </ContextMenuSub>
  )
}

function countIn(tree: FolderTree, folderId: string): number {
  return (tree.conns.get(folderId)?.length ?? 0) + (tree.sub.get(folderId) ?? []).reduce((n, f) => n + countIn(tree, f.id), 0)
}

function FolderNode({ folder, depth }: { folder: ConnectionFolder; depth: number }) {
  const ex = useExplorer()
  const { t } = useI18n()
  const key = `f:${folder.id}`
  const open = ex.expanded.has(key) || ex.visible !== null
  const drop = useItemDrop(folder.id, () => { if (!ex.expanded.has(key)) ex.toggle(key) })
  const over = ex.dropOver === folder.id
  const editable = canEditFolder(ex, folder)

  return (
    <div role="group" className="mb-0.5" {...drop}>
      <ContextMenu>
        <ContextMenuTrigger asChild>
          <div>
            <Row
              depth={depth}
              open={open}
              onToggle={() => ex.toggle(key)}
              draggable={editable}
              onDragStart={(e) => startItemDrag(e, { kind: 'folder', id: folder.id })}
              icon={<FolderGlyph folder={folder} open={open} />}
              label={
                <span className="flex min-w-0 items-center gap-1.5">
                  <span className="truncate font-medium">{folder.name}</span>
                  {folder.shared && (
                    <Tip label={t('folders.sharedHint')}><span className="flex-shrink-0">
                      <Users className="h-3 w-3 text-text-muted" aria-label={t('folders.shared')} />
                    </span></Tip>
                  )}
                </span>
              }
              meta={countIn(ex.tree, folder.id) || undefined}
              className={cn('h-7', over && 'bg-primary/15 text-sidebar-foreground ring-1 ring-primary/60')}
              actions={editable ? <>
                <RowAction label={t('folders.newSub')} onClick={() => ex.newFolder(folder.id)}><FolderPlus className="h-3 w-3" /></RowAction>
                <RowAction label={t('folders.edit')} onClick={() => ex.editFolder(folder)}><Pencil className="h-3 w-3" /></RowAction>
              </> : undefined}
            />
          </div>
        </ContextMenuTrigger>
        {editable && <ContextMenuContent className="w-52">
          <ContextMenuItem className="gap-2 text-xs" onClick={() => ex.newFolder(folder.id)}>
            <FolderPlus className="h-3.5 w-3.5" />
            {t('folders.newSub')}
          </ContextMenuItem>
          <ContextMenuItem className="gap-2 text-xs" onClick={() => ex.editFolder(folder)}>
            <Pencil className="h-3.5 w-3.5" />
            {t('folders.edit')}
          </ContextMenuItem>
          <MoveToMenu current={folder.parentId} exclude={folder.id} shared={folder.shared} onMove={(f) => ex.moveFolder(folder.id, f)} />
          <ContextMenuSeparator />
          <ContextMenuItem className="gap-2 text-xs text-destructive focus:text-destructive" onClick={() => ex.deleteFolder(folder)}>
            <Trash2 className="h-3.5 w-3.5" />
            {t('folders.delete')}
          </ContextMenuItem>
        </ContextMenuContent>}
      </ContextMenu>
      {open && <FolderContents parent={folder.id} depth={depth + 1} />}
    </div>
  )
}

/** The folders, then the connections, of a folder (or of the root). */
function FolderContents({ parent, depth }: { parent: string | null; depth: number }) {
  const ex = useExplorer()
  const { t } = useI18n()
  const k = parent ?? ''
  const folders = (ex.tree.sub.get(k) ?? []).filter((f) => !ex.visible || ex.visible.folders.has(f.id))
  const conns = (ex.tree.conns.get(k) ?? []).filter((c) => !ex.visible || ex.visible.connections.has(c.id))
  if (parent && folders.length === 0 && conns.length === 0) return <Empty depth={depth}>{t('folders.empty')}</Empty>
  return (
    <>
      {folders.map((f) => <FolderNode key={f.id} folder={f} depth={depth} />)}
      {conns.map((c) => c.driver === 'http'
        ? <ApiCollectionNode key={c.id} conn={c} canManage={ex.canManage(c)} depth={depth} />
        : <ConnectionNode key={c.id} conn={c} queries={ex.queriesOf(c.id)} canManage={ex.canManage(c)} depth={depth} />,
      )}
      {parent === null && ex.queriesOf('').length > 0 && <QueriesNode conn={null} database={null} queries={ex.queriesOf('')} depth={depth} />}
    </>
  )
}

type DbEdit = {
  conn: Connection
  database: string
  name: string
  /** PostgreSQL / SQL Server, not the connection's own database. */
  canRename: boolean
  color: string | null
  icon: string | null
  initialColor: string | null
  initialIcon: string | null
}

/** "Edit…" on a database: its name (when it can be renamed), colour and pictogram, saved at once. */
function DatabaseEditDialog({
  edit,
  onChange,
  pending,
  onSave,
}: {
  edit: DbEdit | null
  onChange: (edit: DbEdit | null) => void
  pending: boolean
  onSave: (edit: DbEdit) => void
}) {
  const { t } = useI18n()
  const color = edit?.color ?? null
  const icon = edit?.icon ?? null
  const hex = isLookColor(color) ? LOOK_HEX[color] : undefined
  const name = edit?.name.trim() ?? ''
  const changed = !!edit && (
    (edit.canRename && name !== '' && name !== edit.database) || color !== edit.initialColor || icon !== edit.initialIcon
  )
  const save = () => { if (edit && changed && !pending && (!edit.canRename || name)) onSave(edit) }
  return (
    <Dialog open={edit !== null} onOpenChange={(o) => { if (!o && !pending) onChange(null) }}>
      <DialogContent className="sm:max-w-md bg-card border-border-subtle">
        <DialogHeader>
          <DialogTitle className="text-base">{t('db.editTitle')}</DialogTitle>
        </DialogHeader>
        <form className="min-w-0 space-y-4 py-2" onSubmit={(e) => { e.preventDefault(); save() }}>
          <div className="space-y-1.5">
            <label className="text-xs font-medium text-text-muted" htmlFor="db-edit-name">{t('db.editName')}</label>
            <Input
              id="db-edit-name"
              value={edit?.name ?? ''}
              onChange={(e) => edit && onChange({ ...edit, name: e.target.value })}
              readOnly={!edit?.canRename}
              disabled={!edit?.canRename}
              className="font-mono text-sm"
              autoFocus={edit?.canRename}
              onFocus={(e) => e.currentTarget.select()}
            />
            <p className="text-xs text-muted-foreground">
              {edit?.canRename
                ? t('db.renameHint')
                : edit && edit.conn.database === edit.database ? t('db.editDefaultNoRename') : t('db.editNoRename')}
            </p>
          </div>
          <div className="space-y-1.5">
            <span className="text-xs font-medium text-text-muted">{t('db.editLook')}</span>
            <div className="flex items-center gap-2">
              <IconPicker
                value={icon}
                onChange={(i) => edit && onChange({ ...edit, icon: i })}
                color={color}
                onColorChange={(c) => edit && onChange({ ...edit, color: c })}
                trigger={
                  <Tip label={t('folders.look')}><Button type="button" variant="outline" size="icon" className="h-9 w-9 flex-shrink-0" aria-label={t('folders.look')}>
                    {icon
                      ? <LookIcon name={icon} color={color} className={cn(!hex && 'text-primary/80')} />
                      : <Database className={cn('h-4 w-4', !hex && 'text-primary/80')} style={hex ? { color: hex } : undefined} />}
                  </Button></Tip>
                }
              />
              <span className="min-w-0 flex-1 truncate text-xs text-text-muted">{t('tableLook.hint')}</span>
              <Button type="button" variant="ghost" size="sm" disabled={pending || (!color && !icon)} onClick={() => edit && onChange({ ...edit, color: null, icon: null })}>
                {t('tableLook.reset')}
              </Button>
            </div>
          </div>
        </form>
        <DialogFooter>
          <Button variant="ghost" size="sm" disabled={pending} onClick={() => onChange(null)}>{t('common.cancel')}</Button>
          <Button size="sm" disabled={!changed || pending || (!!edit?.canRename && !name)} onClick={save}>
            {pending && <Loader2 className="mr-1.5 h-3.5 w-3.5 animate-spin" />}
            {t('folders.save')}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}

/** A table's colour and pictogram, or its database's when `table` is empty. */
function TableLookDialog({
  edit,
  onChange,
}: {
  edit: { target: DbTarget; table: string; color: string | null; icon: string | null } | null
  onChange: (edit: { target: DbTarget; table: string; color: string | null; icon: string | null } | null) => void
}) {
  const { t } = useI18n()
  const qc = useQueryClient()
  const save = useMutation({
    mutationFn: (look: { color: string | null; icon: string | null }) =>
      connectionsApi.setTableLook(edit!.target.connectionId, { database: edit!.target.database ?? null, table: edit!.table, ...look }),
    onSuccess: async () => {
      await qc.invalidateQueries({ queryKey: ['table-looks', edit!.target.connectionId] })
      onChange(null)
    },
    onError: (err: unknown) => toast.error(err instanceof Error ? err.message : String(err)),
  })
  const color = edit?.color ?? null
  const icon = edit?.icon ?? null
  const hex = isLookColor(color) ? LOOK_HEX[color] : undefined
  return (
    <Dialog open={edit !== null} onOpenChange={(o) => { if (!o) onChange(null) }}>
      <DialogContent className="sm:max-w-sm bg-card border-border-subtle">
        <DialogHeader>
          <DialogTitle className="text-base">{t(edit?.table ? 'tableLook.title' : 'tableLook.dbTitle')}</DialogTitle>
        </DialogHeader>
        <div className="flex items-center gap-2 py-2">
          <IconPicker
            value={icon}
            onChange={(i) => edit && onChange({ ...edit, icon: i })}
            color={color}
            onColorChange={(c) => edit && onChange({ ...edit, color: c })}
            trigger={
              <Tip label={t('folders.look')}><Button type="button" variant="outline" size="icon" className="h-9 w-9 flex-shrink-0" aria-label={t('folders.look')}>
                {icon
                  ? <LookIcon name={icon} color={color} className={cn(!hex && 'text-primary/80')} />
                  : (() => {
                      const Glyph = edit?.table ? Table2 : Database
                      return <Glyph className={cn('h-4 w-4', !hex && 'text-primary/80')} style={hex ? { color: hex } : undefined} />
                    })()}
              </Button></Tip>
            }
          />
          <span className="truncate font-mono text-sm">{edit?.table || edit?.target.database}</span>
        </div>
        <p className="text-xs text-text-muted">{t('tableLook.hint')}</p>
        <DialogFooter>
          <Button variant="ghost" size="sm" className="mr-auto" disabled={save.isPending || (!color && !icon)} onClick={() => edit && onChange({ ...edit, color: null, icon: null })}>
            {t('tableLook.reset')}
          </Button>
          <Button variant="ghost" size="sm" onClick={() => onChange(null)}>{t('common.cancel')}</Button>
          <Button size="sm" disabled={save.isPending} onClick={() => save.mutate({ color, icon })}>
            {save.isPending && <Loader2 className="mr-1.5 h-3.5 w-3.5 animate-spin" />}
            {t('folders.save')}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}

function FolderDialog({
  initial,
  pending,
  canShare,
  onSave,
  onClose,
}: {
  initial: { folder?: ConnectionFolder | undefined; parentId: string | null } | null
  pending: boolean
  /** May create a shared folder (at the top: a sub-folder is of its parent's kind). */
  canShare: boolean
  onSave: (data: FolderInput) => void
  onClose: () => void
}) {
  const { t } = useI18n()
  const [name, setName] = useState('')
  const [color, setColor] = useState<string | null>(null)
  const [icon, setIcon] = useState<string | null>(null)
  const [shared, setShared] = useState(false)
  useEffect(() => {
    if (!initial) return
    setName(initial.folder?.name ?? '')
    setColor(initial.folder?.color ?? null)
    setIcon(initial.folder?.icon ?? null)
    setShared(false)
  }, [initial])
  const pickShared = canShare && !!initial && !initial.folder && !initial.parentId
  const submit = () => {
    if (!name.trim() || pending) return
    onSave(initial?.folder
      ? { name: name.trim(), color, icon }
      : { name: name.trim(), color, icon, parentId: initial?.parentId ?? null, ...(pickShared && shared ? { shared: true } : {}) })
  }
  return (
    <Dialog open={initial !== null} onOpenChange={(o) => { if (!o) onClose() }}>
      <DialogContent className="sm:max-w-sm bg-card border-border-subtle">
        <DialogHeader>
          <DialogTitle className="text-base">{initial?.folder ? t('folders.edit') : initial?.parentId ? t('folders.newSub') : t('folders.new')}</DialogTitle>
        </DialogHeader>
        <form className="flex items-center gap-2 py-2" onSubmit={(e) => { e.preventDefault(); submit() }}>
          <IconPicker
            value={icon}
            onChange={setIcon}
            color={color}
            onColorChange={setColor}
            trigger={
              <Tip label={t('folders.look')}><Button type="button" variant="outline" size="icon" className="h-9 w-9 flex-shrink-0" aria-label={t('folders.look')}>
                <FolderGlyph folder={{ icon, color }} />
              </Button></Tip>
            }
          />
          <Input
            value={name}
            onChange={(e) => setName(e.target.value)}
            placeholder={t('folders.namePlaceholder')}
            aria-label={t('folders.name')}
            maxLength={120}
            className="h-9 text-sm"
            autoFocus
          />
        </form>
        {pickShared && (
          <label className="flex items-start gap-2 text-sm">
            <Checkbox checked={shared} onCheckedChange={(v) => setShared(v === true)} className="mt-0.5" />
            <span>
              {t('folders.shared')}
              <span className="block text-xs text-text-muted">{t('folders.sharedHint')}</span>
            </span>
          </label>
        )}
        <DialogFooter>
          <Button variant="ghost" size="sm" onClick={onClose}>{t('common.cancel')}</Button>
          <Button size="sm" disabled={!name.trim() || pending} onClick={submit}>
            {pending && <Loader2 className="mr-1.5 h-3.5 w-3.5 animate-spin" />}
            {initial?.folder ? t('folders.save') : t('folders.create')}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  )
}

// ── Folded sidebar ───────────────────────────────────────────────────────

/** The sidebar folded to its icons: a tile per connection, in the tree's order. */
function ConnectionRail({ onNewConnection }: { onNewConnection?: (() => void) | undefined }) {
  const ex = useExplorer()
  const { t } = useI18n()
  const { setOpen } = useSidebar()
  const activeId = useEditorStore((s) => s.activeConnectionId)
  const ordered: Connection[] = []
  const walk = (k: string) => {
    for (const f of ex.tree.sub.get(k) ?? []) walk(f.id)
    ordered.push(...(ex.tree.conns.get(k) ?? []))
  }
  walk('')
  return (
    <div className="hidden min-h-0 flex-1 flex-col items-center gap-1 overflow-y-auto py-2 [scrollbar-width:none] group-data-[collapsible=icon]:flex">
      {onNewConnection && (
        <Tooltip>
          <TooltipTrigger asChild>
            <button
              type="button"
              aria-label={t('conn.new')}
              onClick={onNewConnection}
              className="flex h-8 w-8 flex-shrink-0 items-center justify-center rounded-md text-text-muted hover:bg-sidebar-accent hover:text-foreground"
            >
              <Plus className="h-4 w-4" />
            </button>
          </TooltipTrigger>
          <TooltipContent side="right">{t('conn.new')}</TooltipContent>
        </Tooltip>
      )}
      {onNewConnection && ordered.length > 0 && <div className="my-0.5 h-px w-6 flex-shrink-0 bg-sidebar-border" />}
      {ordered.map((c) => (
        <Tooltip key={c.id}>
          <TooltipTrigger asChild>
            <button
              type="button"
              aria-label={c.name}
              onClick={() => { ex.reveal(c.id); setOpen(true) }}
              className={cn(
                'flex h-8 w-8 flex-shrink-0 items-center justify-center rounded-md hover:bg-sidebar-accent',
                activeId === c.id && 'bg-sidebar-accent ring-1 ring-primary/60',
              )}
            >
              <ConnectionGlyph conn={c} />
            </button>
          </TooltipTrigger>
          <TooltipContent side="right">
            {c.name}
            {c.environment && <span className="ml-1.5 text-[10px] uppercase opacity-70">{c.environment}</span>}
          </TooltipContent>
        </Tooltip>
      ))}
    </div>
  )
}

// ── Root ─────────────────────────────────────────────────────────────────

/**
 * Navicat-like explorer: connections › databases › schemas › tables, views,
 * materialized views, functions — plus the connection's saved queries.
 */
export function DbExplorer({
  connections: dbConnections,
  onNewConnection,
  onEditConnection,
  onDeleteConnection,
  onImport,
  onSync,
  onOverview,
}: {
  connections: Connection[]
  /** Absent without the `create_connections` right. */
  onNewConnection?: (() => void) | undefined
  onEditConnection: (conn: Connection) => void
  onDeleteConnection: (conn: Connection) => void
  onImport: (target: DbTarget) => void
  onSync: (preset?: SyncPreset) => void
  /** Opens the overview page (and its supervision) of a database. */
  onOverview?: ((target: DbTarget) => void) | undefined
}) {
  const { t } = useI18n()
  const qc = useQueryClient()
  const user = useAuthStore((s) => s.user)
  // API collections are connections of driver `http`, listed apart by the server: they share the tree and its folders.
  const { data: apiCollections } = useApiCollections()
  const connections = useMemo(() => [...dbConnections, ...(apiCollections ?? [])], [dbConnections, apiCollections])
  const newApiCollection = onNewConnection ? () => openApiDialog({ kind: 'collection', editing: null }) : undefined
  const { isMobile, setOpenMobile } = useSidebar()
  const activeConnectionId = useEditorStore((s) => s.activeConnectionId)
  const activeDatabase = useEditorStore((s) => s.activeDatabase)
  const [expanded, setExpanded] = useState<Set<string>>(loadExpanded)
  const [search, setSearch] = useState('')
  const [searchFocused, setSearchFocused] = useState(false)
  const [dropTarget, setDropTarget] = useState<DropTarget | null>(null)
  const [structure, setStructure] = useState<{ target: DbTarget; table: SchemaTable } | null>(null)
  const [createDbFor, setCreateDbFor] = useState<Connection | null>(null)
  const [newDbName, setNewDbName] = useState('')
  const [folderEdit, setFolderEdit] = useState<{ folder?: ConnectionFolder; parentId: string | null } | null>(null)
  const [folderDelete, setFolderDelete] = useState<ConnectionFolder | null>(null)
  const [dropOver, setDropOver] = useState<string | null>(null)
  const [renaming, setRenaming] = useState<{ query: SavedQuery; name: string } | null>(null)
  const [shareQueryId, setShareQueryId] = useState<string | null>(null)
  const [timelineQuery, setTimelineQuery] = useState<SavedQuery | null>(null)
  const [deletingQuery, setDeletingQuery] = useState<SavedQuery | null>(null)
  const [dropDb, setDropDb] = useState<{ conn: Connection; database: string } | null>(null)
  const [dbEdit, setDbEdit] = useState<DbEdit | null>(null)
  const [lookEdit, setLookEdit] = useState<{ target: DbTarget; table: string; color: string | null; icon: string | null } | null>(null)

  useEffect(() => {
    try { localStorage.setItem(STORAGE_KEY, JSON.stringify([...expanded])) } catch { /* private mode */ }
  }, [expanded])

  const expand = useCallback((keys: string[]) => {
    setExpanded((s) => (keys.every((k) => s.has(k)) ? s : new Set([...s, ...keys])))
  }, [])

  const { data: folderData } = useQuery(connectionFoldersQuery)
  const folders = useMemo(() => folderData?.folders ?? [], [folderData])
  const tree = useMemo<FolderTree>(() => {
    const ids = new Set(folders.map((f) => f.id))
    const sub = new Map<string, ConnectionFolder[]>()
    const parent = new Map<string, string | null>()
    for (const f of [...folders].sort((a, b) => a.sortOrder - b.sortOrder || a.name.localeCompare(b.name))) {
      const p = f.parentId && ids.has(f.parentId) ? f.parentId : null
      parent.set(f.id, p)
      sub.set(p ?? '', [...(sub.get(p ?? '') ?? []), f])
    }
    const conns = new Map<string, Connection[]>()
    for (const c of connections) {
      const f = folderData?.items[c.id]
      const k = f && ids.has(f) ? f : ''
      conns.set(k, [...(conns.get(k) ?? []), c])
    }
    return { sub, conns, parent }
  }, [folders, folderData, connections])
  const folderOf = useCallback((id: string) => {
    const f = folderData?.items[id]
    return f && tree.parent.has(f) ? f : null
  }, [folderData, tree])

  // The connection (and database) in use, picked from a tab, is revealed, folders included.
  useEffect(() => {
    if (!activeConnectionId) return
    const keys = [`c:${activeConnectionId}`]
    if (activeDatabase) keys.push(`d:${activeConnectionId}${SEP}${activeDatabase}`)
    for (let f = folderOf(activeConnectionId); f; f = tree.parent.get(f) ?? null) keys.push(`f:${f}`)
    expand(keys)
  }, [activeConnectionId, activeDatabase, expand, folderOf, tree])

  // What the command palette opened is shown in the tree.
  const reveal = useExplorerReveal()
  useEffect(() => {
    if (!reveal.keys.length) return
    const keys = [...reveal.keys]
    const conn = reveal.keys.find((k) => k.startsWith('c:'))?.slice(2)
    if (conn) for (let f = folderOf(conn); f; f = tree.parent.get(f) ?? null) keys.push(`f:${f}`)
    expand(keys)
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [reveal.at])

  // A drag ended anywhere (dropped outside, cancelled): nothing is dragged any more.
  useEffect(() => {
    const end = () => { draggedItem = null; setDropOver(null) }
    window.addEventListener('dragend', end, true)
    return () => window.removeEventListener('dragend', end, true)
  }, [])

  const { data: savedData } = useQuery({ queryKey: ['saved-queries'], queryFn: savedQueriesApi.list, staleTime: 60_000 })
  const queriesByConn = useMemo(() => {
    const m = new Map<string, SavedQuery[]>()
    for (const q of savedData?.savedQueries ?? []) {
      const k = q.connectionId ?? ''
      m.set(k, [...(m.get(k) ?? []), q])
    }
    return m
  }, [savedData])

  const driverOf = useCallback((id: string) => connections.find((c) => c.id === id)?.driver, [connections])
  const closeMobile = useCallback(() => { if (isMobile) setOpenMobile(false) }, [isMobile, setOpenMobile])
  const filter = fold(search.trim())
  // The filter goes through every database and collection, not only the open ones.
  const catalog = useDeepCatalog(filter.length >= 2)
  const deep = useMemo(() => (filter ? deepHits(catalog, filter) : null), [catalog, filter])
  const warming = useWarming()
  // Nodes closed by hand while filtering stay closed, though the filter found something inside.
  const [closed, setClosed] = useState<Set<string>>(() => new Set())
  useEffect(() => { setClosed(new Set()) }, [filter])
  const isOpen = useCallback((key: string) => expanded.has(key) || (!!deep?.open.has(key) && !closed.has(key)), [expanded, deep, closed])

  // Searching: the connections matching or holding a match, the folders leading to them, all of a matching folder.
  const visible = useMemo(() => {
    if (!filter) return null
    const shown = { folders: new Set<string>(), connections: new Set<string>() }
    const walk = (k: string, all: boolean): boolean => {
      let any = false
      for (const c of tree.conns.get(k) ?? []) {
        if (all || matches(filter, c.name) || deep?.connections.has(c.id)) { shown.connections.add(c.id); any = true }
      }
      for (const f of tree.sub.get(k) ?? []) {
        const self = all || matches(filter, f.name)
        if (walk(f.id, self) || self) { shown.folders.add(f.id); any = true }
      }
      return any
    }
    walk('', false)
    return shown
  }, [filter, tree, deep])

  const refreshQueries = useCallback(() => { void qc.invalidateQueries({ queryKey: ['saved-queries'] }) }, [qc])
  const failedQuery = useCallback((err: unknown) => toast.error(err instanceof Error ? err.message : String(err)), [])
  const folderKey = connectionFoldersQuery.queryKey
  type FolderData = { folders: ConnectionFolder[]; items: Record<string, string> }
  const refreshFolders = useCallback(() => qc.invalidateQueries({ queryKey: folderKey }), [qc, folderKey])
  const failed = useCallback((err: unknown) => { toast.error(err instanceof Error ? err.message : String(err)); void refreshFolders() }, [refreshFolders])

  const ctx = useMemo<ExplorerCtx>(() => ({
    expanded,
    toggle: (key) => {
      const wasOpen = isOpen(key)
      setExpanded((s) => {
        const n = new Set(s)
        if (wasOpen) n.delete(key)
        else n.add(key)
        return n
      })
      setClosed((s) => {
        const n = new Set(s)
        if (wasOpen) n.add(key)
        else n.delete(key)
        return n
      })
    },
    isOpen,
    filter,
    deep,
    driverOf,
    connectionOf: (id) => connections.find((c) => c.id === id),
    openTable: (target, name) => { void useEditorStore.getState().openTable(name, target); closeMobile() },
    openFunction: (target, fn) => {
      connectionsApi.getFunction(target.connectionId, fn.name, target.database ?? null)
        .then((res) => {
          useEditorStore.getState().openFunction(res.function.name, res.function.source ?? '', res.function.params ?? [], target)
          closeMobile()
        })
        .catch((err: unknown) => toast.error(err instanceof Error ? err.message : String(err)))
    },
    openStructure: (target, table) => setStructure({ target, table }),
    importCsv: (target, table) => {
      const st = useEditorStore.getState()
      void st.openTable(table, target)
      st.setPendingCsvImport(table)
    },
    importWizard: onImport,
    sync: onSync,
    dump: (target, tables, includeData) => {
      const driver = driverOf(target.connectionId)
      connectionsApi.dump(target.connectionId, tables, includeData, target.database ?? null)
        .then((sql) => {
          const ext = driver === 'mongodb' ? 'js' : driver === 'redis' ? 'redis' : 'sql'
          const blob = new Blob([sql], { type: ext === 'js' ? 'text/javascript' : ext === 'redis' ? 'text/plain' : 'text/sql' })
          const url = URL.createObjectURL(blob)
          const a = document.createElement('a')
          a.href = url
          // A Redis pattern (user:*) is not a valid file name.
          a.download = tables.length === 1 ? `${tables[0]!.replace(/[:*?]/g, '_')}.${ext}` : `${target.database ?? 'dump'}.${ext}`
          a.click()
          URL.revokeObjectURL(url)
        })
        .catch((err: unknown) => toast.error(err instanceof Error ? err.message : String(err)))
    },
    askDrop: setDropTarget,
    createDatabase: (conn) => { setNewDbName(''); setCreateDbFor(conn) },
    dropDatabase: (conn, database) => setDropDb({ conn, database }),
    reveal: (id) => {
      const keys = [`c:${id}`]
      for (let f = folderOf(id); f; f = tree.parent.get(f) ?? null) keys.push(`f:${f}`)
      expand(keys)
    },
    editDatabase: (conn, database, look) => {
      const caps = driverCaps(conn.driver)
      setDbEdit({
        conn,
        database,
        name: database,
        canRename: !!caps.renameDatabase && conn.database !== database,
        color: look?.color ?? null,
        icon: look?.icon ?? null,
        initialColor: look?.color ?? null,
        initialIcon: look?.icon ?? null,
      })
    },
    overview: onOverview && ((target) => { onOverview(target); closeMobile() }),
    duplicateConnection: (conn) => {
      const folder = folderOf(conn.id)
      connectionsApi.duplicate(conn.id, `${conn.name} (${t('sq.copySuffix')})`)
        .then(async ({ connection }) => {
          if (folder) await connectionFoldersApi.place(connection.id, folder)
          await Promise.all([qc.invalidateQueries({ queryKey: ['connections'] }), qc.invalidateQueries({ queryKey: ['api-collections'] }), refreshFolders()])
          toast.success(t('conn.duplicateSuccess', { name: connection.name }))
        })
        .catch((err: unknown) => toast.error(err instanceof Error ? err.message : String(err)))
    },
    editConnection: onEditConnection,
    deleteConnection: onDeleteConnection,
    tree,
    visible,
    folders,
    folderOf,
    canShareFolders: can(user, 'manage_connections'),
    queriesOf: (id) => queriesByConn.get(id) ?? [],
    canManage: (conn) => canManageConnection(user, conn),
    editLook: (target, table, look) => setLookEdit({ target, table, color: look?.color ?? null, icon: look?.icon ?? null }),
    dropOver,
    setDropOver,
    moveConnection: (connectionId, folderId) => {
      qc.setQueryData<FolderData>(folderKey, (old) => {
        if (!old) return old
        const items = { ...old.items }
        if (folderId) items[connectionId] = folderId
        else delete items[connectionId]
        return { ...old, items }
      })
      if (folderId) expand([`f:${folderId}`])
      connectionFoldersApi.place(connectionId, folderId).then(() => refreshFolders(), failed)
    },
    moveFolder: (folderId, parentId) => {
      qc.setQueryData<FolderData>(folderKey, (old) => old && { ...old, folders: old.folders.map((f) => (f.id === folderId ? { ...f, parentId } : f)) })
      if (parentId) expand([`f:${parentId}`])
      connectionFoldersApi.update(folderId, { parentId }).then(() => refreshFolders(), failed)
    },
    newFolder: (parentId) => setFolderEdit({ parentId }),
    editFolder: (folder) => setFolderEdit({ folder, parentId: folder.parentId }),
    deleteFolder: setFolderDelete,
    queryAction: (action, q) => {
      if (action === 'rename') setRenaming({ query: q, name: q.name })
      else if (action === 'share') setShareQueryId(q.id)
      else if (action === 'timeline') setTimelineQuery(q)
      else if (action === 'delete') setDeletingQuery(q)
      else {
        const copy: Parameters<typeof savedQueriesApi.create>[0] = { name: `${q.name} (${t('sq.copySuffix')})`, sql: q.sql }
        if (q.connectionId) copy.connectionId = q.connectionId
        if (q.database) copy.database = q.database
        if (q.folder) copy.folder = q.folder
        savedQueriesApi.create(copy).then(refreshQueries, failedQuery)
      }
    },
    userId: user?.id,
  }), [t, refreshQueries, failedQuery, expanded, isOpen, filter, deep, driverOf, connections, closeMobile, onImport, onSync, onEditConnection, onDeleteConnection, onOverview,
    tree, visible, folders, folderOf, queriesByConn, user, dropOver, qc, folderKey, expand, refreshFolders, failed])

  const saveFolder = useMutation({
    mutationFn: ({ id, data }: { id?: string | undefined; data: FolderInput }) =>
      id ? connectionFoldersApi.update(id, data) : connectionFoldersApi.create(data),
    onSuccess: async ({ folder }) => {
      await refreshFolders()
      expand(folder.parentId ? [`f:${folder.parentId}`] : [])
      setFolderEdit(null)
    },
    onError: (err) => toast.error(err instanceof Error ? err.message : String(err)),
  })

  const removeFolder = useMutation({
    mutationFn: (id: string) => connectionFoldersApi.remove(id),
    onSuccess: async () => { await refreshFolders(); setFolderDelete(null) },
    onError: (err) => toast.error(err instanceof Error ? err.message : String(err)),
  })
  const rootDrop = useRootDrop(ctx)

  const handleDrop = async () => {
    if (!dropTarget) return
    const { target, name, type } = dropTarget
    // Run aside: going through the active tab would overwrite the user's query.
    const failed = await runStatement(target.connectionId, dropStatement(driverOf(target.connectionId), type, name), target.database ?? null)
    if (!failed) void qc.invalidateQueries({ queryKey: schemaQuery(target.connectionId, target.database ?? null).queryKey })
    setDropTarget(null)
  }

  const createDb = useMutation({
    mutationFn: ({ conn, name }: { conn: Connection; name: string }) => connectionsApi.createDatabase(conn.id, name),
    onSuccess: async (data, { conn }) => {
      await qc.invalidateQueries({ queryKey: ['databases', conn.id] })
      expand([`c:${conn.id}`, `d:${conn.id}${SEP}${data.name}`])
      toast.success(t('db.createSuccess', { name: data.name }))
      setCreateDbFor(null)
    },
    onError: (err) => toast.error(err instanceof Error ? err.message : t('db.createError')),
  })

  const dropDatabase = useMutation({
    mutationFn: ({ conn, database }: { conn: Connection; database: string }) => connectionsApi.dropDatabase(conn.id, database),
    onSuccess: async (_, { conn, database }) => {
      await qc.invalidateQueries({ queryKey: ['databases', conn.id] })
      qc.removeQueries({ queryKey: schemaQuery(conn.id, database).queryKey })
      toast.success(t('db.dropSuccess', { name: database }))
      setDropDb(null)
    },
    onError: (err) => toast.error(err instanceof Error ? err.message : String(err)),
  })

  const renameDatabase = useMutation({
    mutationFn: ({ conn, database, name }: { conn: Connection; database: string; name: string }) => connectionsApi.renameDatabase(conn.id, database, name),
    onSuccess: async ({ name }, { conn, database }) => {
      // The tabs open on it follow it, as its saved queries did on the server.
      useEditorStore.setState((s) => ({
        tabs: s.tabs.map((x) => (x.connectionId === conn.id && x.database === database ? { ...x, database: name } : x)),
        activeDatabase: s.activeConnectionId === conn.id && s.activeDatabase === database ? name : s.activeDatabase,
      }))
      qc.removeQueries({ queryKey: schemaQuery(conn.id, database).queryKey })
      await Promise.all([qc.invalidateQueries({ queryKey: ['databases', conn.id] }), qc.invalidateQueries({ queryKey: ['saved-queries'] })])
      setExpanded((s) => {
        const old = `d:${conn.id}${SEP}${database}`
        if (!s.has(old)) return s
        const n = new Set(s)
        n.delete(old)
        n.add(`d:${conn.id}${SEP}${name}`)
        return n
      })
      toast.success(t('db.renameSuccess', { name }))
    },
  })

  // "Edit…": the rename first, then the look, carried to the new name.
  const saveDbEdit = useMutation({
    mutationFn: async (e: DbEdit) => {
      const wanted = e.name.trim()
      let name = e.database
      if (e.canRename && wanted && wanted !== e.database) {
        name = (await renameDatabase.mutateAsync({ conn: e.conn, database: e.database, name: wanted })).name
        // Should the look fail, a retry no longer renames.
        setDbEdit((d) => d && { ...d, database: name, name, canRename: false })
      }
      const renamed = name !== e.database
      const lookChanged = e.color !== e.initialColor || e.icon !== e.initialIcon
      if (lookChanged || (renamed && (e.color || e.icon))) {
        await connectionsApi.setTableLook(e.conn.id, { database: name, table: '', color: e.color, icon: e.icon })
      }
      if (renamed && (e.initialColor || e.initialIcon)) {
        await connectionsApi.setTableLook(e.conn.id, { database: e.database, table: '', color: null, icon: null })
      }
      if (lookChanged || renamed) await qc.invalidateQueries({ queryKey: ['table-looks', e.conn.id] })
    },
    onSuccess: () => setDbEdit(null),
    onError: (err) => toast.error(err instanceof Error ? err.message : String(err)),
  })

  const nothingShown = visible !== null && visible.folders.size === 0 && visible.connections.size === 0
  const dropLabel = dropTarget
    ? `DROP ${{ table: 'TABLE', view: 'VIEW', materialized_view: 'MATERIALIZED VIEW', function: 'FUNCTION', procedure: 'PROCEDURE' }[dropTarget.type]}`
    : ''

  return (
    <Ctx.Provider value={ctx}>
      <div className="group-data-[collapsible=icon]:hidden flex items-center gap-1 px-2 pb-2 pt-2">
        <div className="relative flex-1">
          <Search className="pointer-events-none absolute left-2.5 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-text-muted" />
          <Input
            value={search}
            onChange={(e) => setSearch(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === 'Escape') { setSearch(''); e.currentTarget.blur() }
              // Enter: the same text, searched everywhere (commands, tabs, requests) in the palette.
              else if (e.key === 'Enter' && search.trim()) { e.preventDefault(); usePalette.getState().show(search.trim()) }
            }}
            onFocus={() => setSearchFocused(true)}
            onBlur={() => setSearchFocused(false)}
            placeholder={t('explorer.filter')}
            className={cn('h-8 pl-8 text-sm', search ? 'pr-12' : 'pr-14')}
          />
          {search ? (
            <div className="absolute right-2 top-1/2 flex -translate-y-1/2 items-center gap-1.5">
              {warming && filter.length >= 2 && (
                <Tip label={t('explorer.searchingDeep')}><Loader2 className="h-3.5 w-3.5 animate-spin text-text-muted" /></Tip>
              )}
              <button onClick={() => setSearch('')} className="text-text-muted hover:text-foreground" aria-label={t('common.cancel')}>
                <X className="h-3.5 w-3.5" />
              </button>
            </div>
          ) : (
            <Tip label={t('cmd.searchEverywhere')}>
              <button
                type="button"
                onClick={() => usePalette.getState().show()}
                className="absolute right-1.5 top-1/2 -translate-y-1/2 rounded border border-border-subtle bg-sidebar-accent/40 px-1 font-mono text-[10px] leading-4 text-text-muted hover:text-foreground"
              >
                {modKeyLabel()}K
              </button>
            </Tip>
          )}
        </div>
        <div
          aria-hidden={searchFocused}
          className={cn(
            'flex shrink-0 items-center gap-1 overflow-hidden transition-[max-width,opacity,margin] duration-200 ease-out',
            searchFocused ? 'pointer-events-none -ml-1 max-w-0 opacity-0' : 'max-w-[72px] opacity-100',
          )}
        >
          <BarAction label={t('folders.new')} onClick={() => ctx.newFolder(null)}><FolderPlus className="h-4 w-4" /></BarAction>
          {onNewConnection && (
            <BarAction label={t('conn.new')} onClick={onNewConnection}><Plus className="h-4 w-4" /></BarAction>
          )}
        </div>
      </div>

      <div
        role="tree"
        className={cn('group-data-[collapsible=icon]:hidden flex-1 overflow-y-auto rounded-md px-1 pb-2', dropOver === '' && 'bg-primary/5 ring-1 ring-inset ring-primary/40')}
        {...rootDrop}
      >
        {connections.length === 0 && folders.length === 0 ? (
          <div className="flex flex-col items-center px-4 py-6 text-center">
            <EmptyScene className="w-48" />
            <p className="mt-2 text-sm font-medium text-foreground">{t('explorer.emptyTitle')}</p>
            <p className="mt-1 max-w-56 text-xs text-muted-foreground">{t('explorer.emptyHint')}</p>
            {onNewConnection && (
              <Button size="sm" className="mt-4 h-8" onClick={onNewConnection}>
                <Plus className="mr-1 h-3.5 w-3.5" /> {t('conn.new')}
              </Button>
            )}
            {newApiCollection && (
              <>
                <Button size="sm" variant="outline" className="mt-2 h-8" onClick={newApiCollection}>
                  <Globe className="mr-1 h-3.5 w-3.5" /> {t('api.newCollection')}
                </Button>
                <p className="mt-2 max-w-56 text-[11px] text-text-muted">{t('api.emptyHint')}</p>
              </>
            )}
          </div>
        ) : nothingShown ? (
          <p className="px-3 py-2 text-xs text-text-muted">{t('table.noResults')}</p>
        ) : (
          <FolderContents parent={null} depth={0} />
        )}
        {filter && <p className="px-3 pt-2 text-[10px] text-text-muted/70">{t('explorer.filterHint')}</p>}
      </div>

      <ConnectionRail onNewConnection={onNewConnection} />

      <Dialog open={renaming !== null} onOpenChange={(o) => { if (!o) setRenaming(null) }}>
        <DialogContent className="sm:max-w-xs bg-card border-border-subtle">
          <DialogHeader>
            <DialogTitle className="text-base">{t('sq.rename')}</DialogTitle>
          </DialogHeader>
          <form
            className="py-2"
            onSubmit={(e) => {
              e.preventDefault()
              const name = renaming?.name.trim()
              if (!renaming || !name) return
              savedQueriesApi.update(renaming.query.id, { name }).then(() => { refreshQueries(); setRenaming(null) }, failedQuery)
            }}
          >
            <Input value={renaming?.name ?? ''} onChange={(e) => setRenaming((r) => r && { ...r, name: e.target.value })} className="text-sm" autoFocus />
          </form>
        </DialogContent>
      </Dialog>

      <ShareQueryDialog queryId={shareQueryId} onClose={() => setShareQueryId(null)} />

      {timelineQuery && (
        <TimelineModal
          queryId={timelineQuery.id}
          queryName={timelineQuery.name}
          currentSql={useEditorStore.getState().tabs.find((x) => x.savedQueryId === timelineQuery.id)?.sql ?? timelineQuery.sql}
          open
          onOpenChange={(o) => { if (!o) setTimelineQuery(null) }}
        />
      )}

      <TableLookDialog edit={lookEdit} onChange={setLookEdit} />

      <FolderDialog
        initial={folderEdit}
        pending={saveFolder.isPending}
        canShare={ctx.canShareFolders}
        onClose={() => setFolderEdit(null)}
        onSave={(data) => saveFolder.mutate({ id: folderEdit?.folder?.id, data })}
      />

      <Dialog open={folderDelete !== null} onOpenChange={(o) => { if (!o) setFolderDelete(null) }}>
        <DialogContent className="sm:max-w-sm bg-card border-border-subtle">
          <DialogHeader>
            <DialogTitle className="text-base">{t('folders.delete')}</DialogTitle>
          </DialogHeader>
          <p className="text-sm text-muted-foreground">{t('folders.deleteConfirm', { name: folderDelete?.name ?? '' })}</p>
          <DialogFooter>
            <Button variant="ghost" size="sm" onClick={() => setFolderDelete(null)}>{t('common.cancel')}</Button>
            <Button variant="destructive" size="sm" disabled={removeFolder.isPending} onClick={() => folderDelete && removeFolder.mutate(folderDelete.id)}>
              {removeFolder.isPending && <Loader2 className="mr-1.5 h-3.5 w-3.5 animate-spin" />}
              {t('common.delete')}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>

      <Dialog open={dropTarget !== null} onOpenChange={(o) => { if (!o) setDropTarget(null) }}>
        <DialogContent className="sm:max-w-sm bg-card border-border-subtle">
          <DialogHeader>
            <DialogTitle className="text-base">{dropLabel}</DialogTitle>
          </DialogHeader>
          <p className="text-sm text-muted-foreground">
            {dropTarget?.type === 'table'
              ? <>{t('common.dropTable')} <span className="font-mono font-semibold text-foreground">{dropTarget.name}</span> {t('common.dropTableConfirm')}</>
              : <>{t('common.dropView')} <span className="font-mono font-semibold text-foreground">{dropTarget?.name}</span> {t('common.dropViewConfirm')}</>}
          </p>
          {dropTarget?.target.database && (
            <p className="flex items-center gap-1 text-xs text-text-muted">
              <Database className="h-3 w-3" />
              <span className="font-mono">{dropTarget.target.database}</span>
            </p>
          )}
          <DialogFooter className="flex-col gap-2 sm:flex-col">
            <SlideToConfirm variant="destructive" label={dropLabel} onConfirm={handleDrop} />
            <Button variant="ghost" size="sm" className="w-full" onClick={() => setDropTarget(null)}>{t('common.cancel')}</Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>

      <Dialog open={dropDb !== null} onOpenChange={(o) => { if (!o && !dropDatabase.isPending) setDropDb(null) }}>
        <DialogContent className="sm:max-w-sm bg-card border-border-subtle">
          <DialogHeader>
            <DialogTitle className="text-base">{t('db.drop')}</DialogTitle>
          </DialogHeader>
          <p className="text-sm text-muted-foreground">{t('db.dropConfirm', { name: dropDb?.database ?? '' })}</p>
          <p className="flex items-center gap-1 text-xs text-text-muted">
            <Database className="h-3 w-3" />
            <span className="font-mono">{dropDb?.conn.name}</span>
          </p>
          <DialogFooter className="flex-col gap-2 sm:flex-col">
            {dropDatabase.isPending
              ? <div className="flex h-10 items-center justify-center"><Loader2 className="h-4 w-4 animate-spin text-text-muted" /></div>
              : <SlideToConfirm variant="destructive" label={`DROP DATABASE ${dropDb?.database ?? ''}`} onConfirm={() => { if (dropDb) dropDatabase.mutate(dropDb) }} />}
            <Button variant="ghost" size="sm" className="w-full" disabled={dropDatabase.isPending} onClick={() => setDropDb(null)}>{t('common.cancel')}</Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>

      <DatabaseEditDialog edit={dbEdit} onChange={setDbEdit} pending={saveDbEdit.isPending} onSave={(e) => saveDbEdit.mutate(e)} />

      <Dialog open={deletingQuery !== null} onOpenChange={(o) => { if (!o) setDeletingQuery(null) }}>
        <DialogContent className="sm:max-w-sm bg-card border-border-subtle">
          <DialogHeader>
            <DialogTitle className="text-base">{t('sq.deleteTitle')}</DialogTitle>
          </DialogHeader>
          <p className="text-sm text-muted-foreground">{t('sq.deleteConfirm', { name: deletingQuery?.name ?? '' })}</p>
          <DialogFooter>
            <Button variant="ghost" size="sm" onClick={() => setDeletingQuery(null)}>{t('common.cancel')}</Button>
            <Button
              variant="destructive"
              size="sm"
              autoFocus
              onClick={() => {
                if (!deletingQuery) return
                savedQueriesApi.delete(deletingQuery.id).then(refreshQueries, failedQuery)
                setDeletingQuery(null)
              }}
            >
              {t('common.delete')}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>

      <Dialog open={createDbFor !== null} onOpenChange={(o) => { if (!o) setCreateDbFor(null) }}>
        <DialogContent className="sm:max-w-xs bg-card border-border-subtle">
          <DialogHeader>
            <DialogTitle className="text-base">{t('db.createTitle')}</DialogTitle>
          </DialogHeader>
          <div className="py-2">
            <Input
              value={newDbName}
              onChange={(e) => setNewDbName(e.target.value)}
              placeholder={t('db.createPlaceholder')}
              className="font-mono text-sm"
              autoFocus
              onKeyDown={(e) => {
                if (e.key === 'Enter' && newDbName.trim() && createDbFor) createDb.mutate({ conn: createDbFor, name: newDbName.trim() })
              }}
            />
          </div>
          <DialogFooter>
            <Button variant="ghost" size="sm" onClick={() => setCreateDbFor(null)}>{t('common.cancel')}</Button>
            <Button
              size="sm"
              disabled={!newDbName.trim() || createDb.isPending}
              onClick={() => createDbFor && createDb.mutate({ conn: createDbFor, name: newDbName.trim() })}
            >
              {createDb.isPending && <Loader2 className="mr-1.5 h-3.5 w-3.5 animate-spin" />}
              {t('db.createConfirm')}
            </Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>

      <Sheet open={structure !== null} onOpenChange={(o) => { if (!o) setStructure(null) }}>
        <SheetContent className="flex flex-col overflow-hidden bg-card sm:max-w-3xl">
          <SheetHeader>
            <SheetTitle>
              {structure?.table.name ? t('table.modifyStructure') : t('table.newTable')}
              {structure?.target.database && <span className="ml-2 font-mono text-xs font-normal text-text-muted">{structure.target.database}</span>}
            </SheetTitle>
          </SheetHeader>
          {structure && (
            <TableStructureEditor
              table={structure.table}
              connectionId={structure.target.connectionId}
              database={structure.target.database ?? null}
              driver={(driverOf(structure.target.connectionId) ?? 'postgresql') as StructureDialect}
              onClose={() => {
                void qc.invalidateQueries({ queryKey: schemaQuery(structure.target.connectionId, structure.target.database ?? null).queryKey })
                setStructure(null)
              }}
            />
          )}
        </SheetContent>
      </Sheet>
    </Ctx.Provider>
  )
}
