import { useState, useCallback, useRef, useMemo, useEffect } from 'react'
import { useQuery } from '@tanstack/react-query'
import { useI18n } from '@/i18n'
import { useCopilotInfo } from '@/api/settings'
import {
  DndContext,
  PointerSensor,
  useSensor,
  useSensors,
  closestCenter,
  type DragEndEvent,
} from '@dnd-kit/core'
import {
  SortableContext,
  horizontalListSortingStrategy,
  verticalListSortingStrategy,
  useSortable,
} from '@dnd-kit/sortable'
import { CSS } from '@dnd-kit/utilities'
import {
  Loader2, AlertCircle, CheckCircle2, TableIcon,
  ChevronLeft, ChevronRight, ChevronsLeft, ChevronsRight,
  RefreshCw, ArrowUp, ArrowDown, ArrowUpDown, GripVertical,
  Filter, ArrowDownUp, Plus, Trash2, Copy, Download, X,
  ChevronDown, Pencil, ClipboardCopy, CalendarIcon, ListPlus,
  Upload, ScanSearch, Pin, PinOff, EyeOff, Eye, ArrowLeftRight, RefreshCcw, Sparkles, History, TextCursorInput, Wand2,
} from 'lucide-react'
import {
  ContextMenu,
  ContextMenuContent,
  ContextMenuItem,
  ContextMenuSeparator,
  ContextMenuTrigger,
} from '@/components/ui/context-menu'
import {
  Dialog,
  DialogContent,
  DialogHeader,
  DialogTitle,
} from '@/components/ui/dialog'
import { Popover, PopoverContent, PopoverTrigger } from '@/components/ui/popover'
import { Calendar } from '@/components/ui/calendar'
import { format, parseISO } from 'date-fns'
import { fr } from 'date-fns/locale'
import { toast } from 'sonner'
import { connectionsApi, type DbDriver, schemaQuery } from '@/api/connections'
import { useEditorStore, type QueryColumn, type SortBy, type SortEntry, type FilterRow } from '@/stores/editor.store'
import {
  deleteRowsStatement,
  editorDataType,
  explainToggle,
  exportAsStatements,
  filteredTableQuery,
  insertRowStatement,
  isCellEditable,
  isMongo,
  isRedis,
  keyColumns,
  quoteIdent,
  tableQuery,
  tableRef,
  updateCellStatement,
  updateRowStatements,
} from '@/lib/query-dialect'
import { driverCaps } from '@/lib/drivers'
import { runStatement } from '@/lib/run-statement'
import { explainError } from '@/stores/copilot.store'
import { fixQuery } from '@/api/copilot'
import { useCopilotAssist } from '@/stores/copilot-assist.store'
import { FixDialog, type FixProposal } from '@/components/copilot/FixDialog'
import { SlideToConfirm } from '@/components/ui/slide-to-confirm'
import { cn, copyText, uuid } from '@/lib/utils'
import { Button } from '@/components/ui/button'
import { Input } from '@/components/ui/input'
import { Checkbox } from '@/components/ui/checkbox'
import { Switch } from '@/components/ui/switch'
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu'
import {
  Sheet,
  SheetContent,
  SheetHeader,
  SheetTitle,
  SheetFooter,
} from '@/components/ui/sheet'
import { Label } from '@/components/ui/label'
import { ResultsPanelTabs } from '@/components/results/ResultsPanelTabs'
import { PlanView } from '@/components/results/PlanView'
import { ExplainButton } from '@/components/results/ExplainButton'
import { usePlanStore } from '@/stores/plan.store'
import { supportsPlan } from '@/lib/plan'
import { Tip } from '@/components/ui/tooltip'
import { Command, CommandEmpty, CommandGroup, CommandInput, CommandItem, CommandList } from '@/components/ui/command'
import { CodeEditor } from '@/components/api/CodeEditor'
import {
  FILTER_OPERATORS,
  filterHasValue,
  filterHistoryKey,
  filtersToText,
  isRawFilter,
  parseFilterText,
  relativeTime,
  searchFilterHistory,
  type FilterHistoryEntry,
} from '@/lib/table-filters'
import { clearFilterHistory, recordFilterHistory, removeFilterHistory, useFilterHistoryStore } from '@/stores/filter-history.store'

const DEFAULT_COL_W = 180
const MIN_COL_W = 60
const PAGE_SIZE_OPTIONS = [25, 50, 100, 250, 500]

type CellRef = { rowIdx: number; colName: string }

// ── Per-tab state that persists across tab switches ─
type TabLocalState = {
  showFilter: boolean
  /** The filter bar shows the filters as text. */
  filterTextMode: boolean
  /** Filter text being edited (null = the text of `filters`). */
  filterText: string | null
  showSort: boolean
  filters: FilterRow[]
  sorts: SortEntry[]
  selected: Set<number>
  colWidths: Record<string, number>
  colOrder: string[] | null
  pinnedCols: string[]
  hiddenCols: string[]
}

// Module-level map so it survives component unmount/remount
const _tabStates = new Map<string, TabLocalState>()

function defaultTabState(): TabLocalState {
  return { showFilter: false, filterTextMode: false, filterText: null, showSort: false, filters: [], sorts: [], selected: new Set(), colWidths: {}, colOrder: null, pinnedCols: [], hiddenCols: [] }
}

// ── Pagination bar ───────────────────────────────
export function PaginationBar({
  page, totalPages, pageSize, totalRows, onPage, onPageSize, onRefresh, onExport,
}: {
  page: number; totalPages: number; pageSize: number; totalRows: number
  onPage: (p: number) => void; onPageSize: (s: number) => void; onRefresh?: () => void
  onExport?: (format: 'csv' | 'json' | 'sql') => void
}) {
  const { t } = useI18n()
  const [inputValue, setInputValue] = useState('')
  const commitInput = () => {
    const n = parseInt(inputValue, 10)
    if (!isNaN(n)) onPage(Math.max(0, Math.min(totalPages - 1, n - 1)))
    setInputValue('')
  }
  const start = page * pageSize + 1
  const end = Math.min((page + 1) * pageSize, totalRows)

  return (
    <div className="flex items-center justify-between h-9 px-3 border-t border-border-subtle bg-surface flex-shrink-0 gap-2">
      <div className="flex items-center gap-2 flex-shrink-0">
        <span className="text-[11px] text-text-muted whitespace-nowrap hidden sm:block">{t('results.perPage')}</span>
        <DropdownMenu>
          <DropdownMenuTrigger asChild>
            <Button variant="outline" size="sm" className="h-6 w-16 px-2 text-xs justify-between">
              {pageSize === 10000 ? t('results.all') : pageSize}<ChevronRight className="h-3 w-3 rotate-90 opacity-50" />
            </Button>
          </DropdownMenuTrigger>
          <DropdownMenuContent align="start" className="min-w-[4rem]">
            {PAGE_SIZE_OPTIONS.map((s) => (
              <DropdownMenuItem key={s} className={cn('text-xs', s === pageSize && 'text-primary font-medium')}
                onClick={() => onPageSize(s)}>{s}</DropdownMenuItem>
            ))}
            <DropdownMenuItem className={cn('text-xs', pageSize === 10000 && 'text-primary font-medium')}
              onClick={() => onPageSize(10000)}>{t('results.all')}</DropdownMenuItem>
          </DropdownMenuContent>
        </DropdownMenu>
      </div>
      <span className="text-[11px] text-text-muted tabular-nums hidden md:flex items-center gap-1 flex-shrink-0">
        {start.toLocaleString('fr-FR')}–{end.toLocaleString('fr-FR')}
        <span className="opacity-50">/</span>
        {totalRows.toLocaleString('fr-FR')}
      </span>
      <div className="flex items-center gap-1 flex-shrink-0">
        {onExport && (
          <DropdownMenu>
            <DropdownMenuTrigger asChild>
              <Button variant="ghost" size="sm" className="h-6 px-1.5 text-xs gap-1 mr-0.5">
                <Download className="h-3.5 w-3.5" />
                <ChevronDown className="h-3 w-3 opacity-50" />
              </Button>
            </DropdownMenuTrigger>
            <DropdownMenuContent align="end">
              <DropdownMenuItem className="text-xs" onClick={() => onExport('csv')}>{t('sel.exportAsCsv')}</DropdownMenuItem>
              <DropdownMenuItem className="text-xs" onClick={() => onExport('json')}>{t('sel.exportAsJson')}</DropdownMenuItem>
              <DropdownMenuItem className="text-xs" onClick={() => onExport('sql')}>{t('sel.exportAsSql')}</DropdownMenuItem>
            </DropdownMenuContent>
          </DropdownMenu>
        )}
        {onRefresh && (
          <Button variant="ghost" size="sm" className="h-6 w-6 p-0 mr-1" onClick={onRefresh}><RefreshCw className="h-3.5 w-3.5" /></Button>
        )}
        <Button variant="ghost" size="sm" className="h-6 w-6 p-0" disabled={page === 0} onClick={() => onPage(0)}><ChevronsLeft className="h-3.5 w-3.5" /></Button>
        <Button variant="ghost" size="sm" className="h-6 w-6 p-0" disabled={page === 0} onClick={() => onPage(page - 1)}><ChevronLeft className="h-3.5 w-3.5" /></Button>
        {page > 0 && <Button variant="ghost" size="sm" className="h-6 min-w-6 px-1.5 text-xs text-text-muted" onClick={() => onPage(page - 1)}>{page}</Button>}
        <Input className="h-6 w-10 text-center text-xs px-1 tabular-nums"
          value={inputValue !== '' ? inputValue : String(page + 1)}
          onChange={(e) => setInputValue(e.target.value)}
          onBlur={commitInput}
          onKeyDown={(e) => { if (e.key === 'Enter') { commitInput(); (e.target as HTMLInputElement).blur() }; if (e.key === 'Escape') { setInputValue(''); (e.target as HTMLInputElement).blur() } }}
          onFocus={(e) => { setInputValue(String(page + 1)); e.target.select() }}
        />
        {page < totalPages - 1 && <Button variant="ghost" size="sm" className="h-6 min-w-6 px-1.5 text-xs text-text-muted" onClick={() => onPage(page + 1)}>{page + 2}</Button>}
        <Button variant="ghost" size="sm" className="h-6 w-6 p-0" disabled={page >= totalPages - 1} onClick={() => onPage(page + 1)}><ChevronRight className="h-3.5 w-3.5" /></Button>
        <Button variant="ghost" size="sm" className="h-6 w-6 p-0" disabled={page >= totalPages - 1} onClick={() => onPage(totalPages - 1)}><ChevronsRight className="h-3.5 w-3.5" /></Button>
        <span className="text-[11px] text-text-muted tabular-nums ml-1 hidden sm:block">/ {totalPages}</span>
      </div>
    </div>
  )
}

// ── Column resize handle ─────────────────────────
function ResizeHandle({ onResize }: { onResize: (delta: number) => void }) {
  const startX = useRef(0)
  const onPointerDown = useCallback((e: React.PointerEvent) => {
    e.preventDefault(); e.stopPropagation()
    startX.current = e.clientX
    const target = e.currentTarget as HTMLElement
    target.setPointerCapture(e.pointerId)
    const onMove = (ev: PointerEvent) => { onResize(ev.clientX - startX.current); startX.current = ev.clientX }
    const onUp = () => { target.removeEventListener('pointermove', onMove); target.removeEventListener('pointerup', onUp) }
    target.addEventListener('pointermove', onMove); target.addEventListener('pointerup', onUp)
  }, [onResize])

  return <div onPointerDown={onPointerDown} className="absolute right-0 top-0 bottom-0 w-1.5 cursor-col-resize z-20 hover:bg-primary/30 active:bg-primary/50 transition-colors" />
}

// ── Sortable column header ───────────────────────
function SortableColumnHeader({ col, width, sortBy, sortMulti, onSort, onResize, isPinned, hiddenCount, stickyLeft, onAddFilter, onPin, onHide, onFitWidth, onShowHidden }: {
  col: QueryColumn; width: number; sortBy: SortBy; sortMulti: SortEntry[]
  onSort: (e: React.MouseEvent) => void; onResize: (delta: number) => void
  isPinned: boolean; hiddenCount: number; stickyLeft?: number
  onAddFilter: () => void; onPin: () => void; onHide: () => void; onFitWidth: () => void; onShowHidden: () => void
}) {
  const { t } = useI18n()
  const hasHidden = hiddenCount > 0
  const { attributes, listeners, setNodeRef, transform, transition, isDragging } = useSortable({ id: col.name })
  const isSticky = stickyLeft !== undefined
  return (
    <ContextMenu>
      <ContextMenuTrigger asChild>
        <div ref={setNodeRef}
          className={cn('relative flex items-center gap-0.5 border-r border-border-subtle flex-shrink-0 select-none', isSticky && 'bg-surface-raised border-r-primary/20')}
          style={{ width, transform: CSS.Transform.toString(transform ? { ...transform, y: 0, scaleX: 1, scaleY: 1 } : null), transition, opacity: isDragging ? 0.5 : 1, zIndex: isDragging ? 30 : isSticky ? 11 : undefined, position: isSticky ? 'sticky' : undefined, left: stickyLeft }}>
          <span {...attributes} {...listeners}
            className="flex items-center justify-center w-5 flex-shrink-0 cursor-grab active:cursor-grabbing text-text-muted/30 hover:text-text-muted/70 transition-colors"
            onClick={(e) => e.stopPropagation()}>
            <GripVertical className="h-3 w-3" />
          </span>
          <button type="button" onClick={onSort} className="flex items-center gap-1 min-w-0 flex-1 hover:text-foreground transition-colors">
            {isPinned && <Pin className="h-2.5 w-2.5 text-primary/60 flex-shrink-0" />}
            <span className="text-[11px] font-semibold text-muted-foreground flex-shrink-0">{col.name}</span>
            <span className="text-[10px] text-text-muted/50 font-mono truncate">{col.dataType}</span>
            {(() => {
              const sortIdx = sortMulti.findIndex((s) => s.column === col.name)
              if (sortIdx >= 0) {
                const dir = sortMulti[sortIdx]!.direction
                return (
                  <span className="flex items-center gap-0.5 flex-shrink-0">
                    {dir === 'asc' ? <ArrowUp className="h-3 w-3 text-primary" /> : <ArrowDown className="h-3 w-3 text-primary" />}
                    {sortMulti.length > 1 && <span className="text-[9px] text-primary font-bold tabular-nums">{sortIdx + 1}</span>}
                  </span>
                )
              }
              return <ArrowUpDown className="h-3 w-3 text-text-muted/20 flex-shrink-0" />
            })()}
          </button>
          <ResizeHandle onResize={onResize} />
        </div>
      </ContextMenuTrigger>
      <ContextMenuContent className="w-52">
        <ContextMenuItem className="gap-2 text-xs" onClick={onAddFilter}>
          <Filter className="h-3.5 w-3.5" />{t('table.addFilter')}
        </ContextMenuItem>
        <ContextMenuItem className="gap-2 text-xs" onClick={onPin}>
          {isPinned ? <PinOff className="h-3.5 w-3.5" /> : <Pin className="h-3.5 w-3.5" />}
          {isPinned ? t('col.unpin') : t('col.pin')}
        </ContextMenuItem>
        <ContextMenuSeparator />
        <ContextMenuItem className="gap-2 text-xs" onClick={onFitWidth}>
          <ArrowLeftRight className="h-3.5 w-3.5" />{t('col.fitWidth')}
        </ContextMenuItem>
        <ContextMenuSeparator />
        <ContextMenuItem className="gap-2 text-xs" onClick={onHide}>
          <EyeOff className="h-3.5 w-3.5" />{t('col.hide')}
        </ContextMenuItem>
        {hasHidden && (
          <ContextMenuItem className="gap-2 text-xs" onClick={onShowHidden}>
            <Eye className="h-3.5 w-3.5" />{t('col.showHidden', { count: String(hiddenCount) })}
          </ContextMenuItem>
        )}
      </ContextMenuContent>
    </ContextMenu>
  )
}

// ── Filter Panel ─────────────────────────────────
/** Filters applied before on this table: search, apply, remove. */
function FilterHistoryButton({ historyKey, onPick }: { historyKey: string; onPick: (entry: FilterHistoryEntry) => void }) {
  const { t, locale } = useI18n()
  const entries = useFilterHistoryStore((s) => s.byTable[historyKey]) ?? []
  const [open, setOpen] = useState(false)
  const [search, setSearch] = useState('')
  const shown = searchFilterHistory(entries, search)
  const now = Date.now()
  return (
    <Popover open={open} onOpenChange={(o) => { setOpen(o); if (!o) setSearch('') }}>
      <PopoverTrigger asChild>
        <Tip label={t('table.filterHistoryHint')}>
          <Button variant="ghost" size="sm" className="h-7 text-xs gap-1">
            <History className="h-3 w-3" />{t('table.filterHistory')}
            {entries.length > 0 && <span className="ml-0.5 text-text-muted text-[10px]">{entries.length}</span>}
          </Button>
        </Tip>
      </PopoverTrigger>
      <PopoverContent className="w-[480px] p-0" align="start">
        <Command shouldFilter={false}>
          <CommandInput value={search} onValueChange={setSearch} placeholder={t('table.filterHistorySearch')} className="h-8 text-xs" />
          <CommandList className="max-h-72">
            <CommandEmpty className="py-3 text-xs text-center text-text-muted">{t('table.filterHistoryEmpty')}</CommandEmpty>
            {shown.length > 0 && (
              <CommandGroup>
                {shown.map((e) => (
                  <CommandItem key={e.at} value={String(e.at)} className="group text-xs gap-2 items-start"
                    onSelect={() => { setOpen(false); setSearch(''); onPick(e) }}>
                    <span className="flex-1 min-w-0 font-mono text-[11px] break-all line-clamp-3">{e.text}</span>
                    <span className="shrink-0 text-[10px] text-text-muted whitespace-nowrap">{relativeTime(e.at, now, locale)}</span>
                    <Tip label={t('table.filterHistoryRemove')}>
                      <button type="button" className="shrink-0 rounded p-0.5 text-text-muted opacity-0 group-hover:opacity-100 hover:text-destructive"
                        onClick={(ev) => { ev.stopPropagation(); removeFilterHistory(historyKey, e.at) }}>
                        <X className="h-3 w-3" />
                      </button>
                    </Tip>
                  </CommandItem>
                ))}
              </CommandGroup>
            )}
          </CommandList>
          {entries.length > 0 && (
            <div className="border-t border-border-subtle p-1">
              <Button variant="ghost" size="sm" className="h-7 w-full justify-start text-xs gap-1.5 text-destructive hover:text-destructive"
                onClick={() => { clearFilterHistory(historyKey); setSearch('') }}>
                <Trash2 className="h-3 w-3" />{t('table.filterHistoryClear')}
              </Button>
            </div>
          )}
        </Command>
      </PopoverContent>
    </Popover>
  )
}

function FilterPanel({ driver, columns, filters, setFilters, textMode, setTextMode, text, setText, historyKey, onApply, onClear }: {
  driver: DbDriver | undefined
  columns: QueryColumn[]; filters: FilterRow[]; setFilters: (f: FilterRow[]) => void
  textMode: boolean; setTextMode: (on: boolean) => void
  /** Text being edited; null = the text of `filters`. */
  text: string | null; setText: (text: string | null) => void
  historyKey: string | null
  onApply: (rows: FilterRow[]) => void; onClear: () => void
}) {
  const { t } = useI18n()
  const addFilter = () => setFilters([...filters, { column: columns[0]?.name ?? '', operator: '=', value: '' }])
  const removeFilter = (i: number) => setFilters(filters.filter((_, j) => j !== i))
  const updateFilter = (i: number, patch: Partial<FilterRow>) =>
    setFilters(filters.map((f, j) => j === i ? { ...f, ...patch } : f))
  const canText = !isRedis(driver)
  // A filter applied as raw text has no row form: it stays in text.
  const showText = canText && (textMode || isRawFilter(filters))
  const currentText = text ?? filtersToText(driver, filters, columns)
  const [error, setError] = useState<'convert' | 'rows' | null>(null)
  const recent = useFilterHistoryStore((s) => (historyKey ? s.byTable[historyKey] : undefined))

  const apply = () => {
    if (!showText) { onApply(filters); return }
    const parsed = parseFilterText(driver, currentText, columns)
    if (parsed.kind === 'error') { setError('convert'); return }
    setError(null)
    onApply(parsed.rows)
  }
  const applyRef = useRef(apply)
  applyRef.current = apply

  const toggleText = () => {
    if (!showText) { setError(null); setText(null); setTextMode(true); return }
    const parsed = parseFilterText(driver, currentText, columns)
    if (parsed.kind !== 'rows') { setError(parsed.kind === 'raw' ? 'rows' : 'convert'); return }
    setError(null)
    setFilters(parsed.rows)
    setText(null)
    setTextMode(false)
  }

  useEffect(() => {
    const handler = (e: KeyboardEvent) => {
      if (e.defaultPrevented) return
      if ((e.ctrlKey || e.metaKey) && e.key === 'Enter') { e.preventDefault(); applyRef.current() }
    }
    window.addEventListener('keydown', handler)
    return () => window.removeEventListener('keydown', handler)
  }, [])

  return (
    <div className="px-3 py-2 border-b border-border-subtle bg-surface space-y-2">
      {showText && (
        <div className="space-y-1"
          onKeyDownCapture={(e) => {
            // Before CodeMirror, whose Ctrl+Enter inserts a line.
            if ((e.ctrlKey || e.metaKey) && e.key === 'Enter') { e.preventDefault(); e.stopPropagation(); apply() }
          }}>
          <div className="h-[72px]">
            <CodeEditor value={currentText} language={isMongo(driver) ? 'javascript' : 'sql'} wrap
              placeholder={t(isMongo(driver) ? 'table.filterTextHintMongo' : 'table.filterTextHint')}
              onChange={(v) => { setText(v); setError(null) }} />
          </div>
          {error && (
            <p className="flex items-center gap-1 text-[11px] text-destructive">
              <AlertCircle className="h-3 w-3" />{t(error === 'rows' ? 'table.filterNoRows' : 'table.filterNotConvertible')}
            </p>
          )}
        </div>
      )}
      {!showText && filters.length === 0 && recent && recent.length > 0 && (
        <div className="flex items-center gap-1.5 min-w-0 overflow-hidden">
          <span className="shrink-0 text-[11px] text-text-muted">{t('table.filterRecent')}</span>
          {recent.slice(0, 5).map((e) => (
            <Tip key={e.at} label={e.text}>
              <button type="button" onClick={() => onApply(e.filters)}
                className="min-w-0 max-w-[240px] truncate rounded border border-border-subtle px-1.5 py-0.5 font-mono text-[11px] text-text-muted hover:bg-surface-overlay hover:text-foreground">
                {e.text}
              </button>
            </Tip>
          ))}
        </div>
      )}
      {!showText && filters.map((f, i) => (
        <div key={i} className="flex items-center gap-1.5">
          <DropdownMenu>
            <DropdownMenuTrigger asChild>
              <Button variant="outline" size="sm" className="h-7 min-w-[100px] px-2 text-xs justify-between">
                {f.column}<ChevronDown className="h-3 w-3 opacity-50" />
              </Button>
            </DropdownMenuTrigger>
            <DropdownMenuContent className="max-h-56 overflow-y-auto">
              {columns.map((col) => (
                <DropdownMenuItem key={col.name} className="text-xs" onClick={() => updateFilter(i, { column: col.name })}>{col.name}</DropdownMenuItem>
              ))}
            </DropdownMenuContent>
          </DropdownMenu>
          <DropdownMenu>
            <DropdownMenuTrigger asChild>
              <Button variant="outline" size="sm" className="h-7 w-24 px-2 text-xs justify-between">
                {f.operator}<ChevronDown className="h-3 w-3 opacity-50" />
              </Button>
            </DropdownMenuTrigger>
            <DropdownMenuContent>
              {FILTER_OPERATORS.map((op) => (
                <DropdownMenuItem key={op} className="text-xs" onClick={() => updateFilter(i, { operator: op })}>{op}</DropdownMenuItem>
              ))}
            </DropdownMenuContent>
          </DropdownMenu>
          {filterHasValue(f.operator) && (
            <Input value={f.value} onChange={(e) => updateFilter(i, { value: e.target.value })}
              placeholder={t(f.operator === 'IN' || f.operator === 'NOT IN' ? 'table.filterValueList' : 'table.filterValue')} className="h-7 text-xs flex-1 min-w-[120px]"
              onKeyDown={(e) => { if ((e.ctrlKey || e.metaKey) && e.key === 'Enter') { e.preventDefault(); apply() } }} />
          )}
          <Button variant="ghost" size="sm" className="h-7 w-7 p-0" onClick={() => removeFilter(i)}><X className="h-3.5 w-3.5" /></Button>
        </div>
      ))}
      <div className="flex items-center gap-2">
        {!showText && (
          <Button variant="ghost" size="sm" className="h-7 text-xs gap-1" onClick={addFilter}><Plus className="h-3 w-3" />{t('table.addFilter')}</Button>
        )}
        {canText && (
          <Tip label={t(showText ? 'table.filterVisualModeHint' : 'table.filterTextModeHint')}>
            <Button variant={showText ? 'secondary' : 'ghost'} size="sm" className="h-7 text-xs gap-1" onClick={toggleText}>
              <TextCursorInput className="h-3 w-3" />{t('table.filterTextMode')}
            </Button>
          </Tip>
        )}
        {showText && (
          <Tip label={t('table.filterCopy')}>
            <Button variant="ghost" size="sm" className="h-7 w-7 p-0" disabled={!currentText.trim()}
              onClick={() => { void copyText(currentText).then(() => toast.success(t('table.filterCopied'))) }}>
              <Copy className="h-3 w-3" />
            </Button>
          </Tip>
        )}
        {historyKey && <FilterHistoryButton historyKey={historyKey} onPick={(e) => onApply(e.filters)} />}
        <div className="flex-1" />
        {filters.length > 0 && (
          <Button variant="ghost" size="sm" className="h-7 text-xs text-destructive hover:text-destructive" onClick={onClear}>{t('table.removeFilters')}</Button>
        )}
        <Tip label="Ctrl+Enter"><Button size="sm" className="h-7 text-xs" onClick={apply}>{t('table.applyFilters')}</Button></Tip>
      </div>
    </div>
  )
}

// ── Sortable sort row ────────────────────────────
function SortableRow({ id, children }: { id: string; children: (handle: React.ReactNode) => React.ReactNode }) {
  const { attributes, listeners, setNodeRef, transform, transition, isDragging } = useSortable({ id })
  const handle = (
    <span {...attributes} {...listeners}
      className="cursor-grab active:cursor-grabbing text-text-muted/40 hover:text-text-muted/80 flex-shrink-0">
      <GripVertical className="h-3.5 w-3.5" />
    </span>
  )
  return (
    <div ref={setNodeRef}
      style={{ transform: CSS.Transform.toString(transform), transition, opacity: isDragging ? 0.4 : 1, zIndex: isDragging ? 20 : undefined }}
    >
      {children(handle)}
    </div>
  )
}

// ── Sort Panel (multi-sort with reorder) ─────────
function SortPanel({ columns, sorts, setSorts, onApply, onClear }: {
  columns: QueryColumn[]; sorts: SortEntry[]; setSorts: (s: SortEntry[]) => void; onApply: () => void; onClear: () => void
}) {
  const { t } = useI18n()
  useEffect(() => {
    const handler = (e: KeyboardEvent) => {
      if (e.defaultPrevented) return
      if ((e.ctrlKey || e.metaKey) && e.key === 'Enter') { e.preventDefault(); onApply() }
    }
    window.addEventListener('keydown', handler)
    return () => window.removeEventListener('keydown', handler)
  }, [onApply])

  const sensors = useSensors(useSensor(PointerSensor, { activationConstraint: { distance: 4 } }))
  const ids = sorts.map((_, i) => `sort-${i}`)

  const handleDragEnd = (e: DragEndEvent) => {
    const { active, over } = e
    if (!over || active.id === over.id) return
    const fromIdx = ids.indexOf(String(active.id))
    const toIdx = ids.indexOf(String(over.id))
    if (fromIdx === -1 || toIdx === -1) return
    const next = [...sorts]
    const [moved] = next.splice(fromIdx, 1)
    next.splice(toIdx, 0, moved!)
    setSorts(next)
  }

  const updateSort = (i: number, patch: Partial<SortEntry>) =>
    setSorts(sorts.map((s, j) => j === i ? { ...s, ...patch } : s))
  const removeSort = (i: number) => setSorts(sorts.filter((_, j) => j !== i))
  return (
    <div className="px-3 py-2 border-b border-border-subtle bg-surface space-y-2">
      <DndContext sensors={sensors} collisionDetection={closestCenter} onDragEnd={handleDragEnd}>
        <SortableContext items={ids} strategy={verticalListSortingStrategy}>
          {sorts.map((s, i) => (
            <SortableRow key={ids[i]} id={ids[i]!}>
              {(handle) => (
                <div className="flex items-center gap-2 text-xs">
                  {handle}
                  <span className="text-text-muted flex-shrink-0">{i === 0 ? t('table.sortBy') : t('table.thenBy')}</span>
                  <DropdownMenu>
                    <DropdownMenuTrigger asChild>
                      <Button variant="outline" size="sm" className="h-6 px-2 text-xs gap-1 font-semibold">
                        {s.column}<ChevronDown className="h-3 w-3 opacity-50" />
                      </Button>
                    </DropdownMenuTrigger>
                    <DropdownMenuContent className="max-h-56 overflow-y-auto">
                      {columns.map((col) => (
                        <DropdownMenuItem key={col.name} className="text-xs" onClick={() => updateSort(i, { column: col.name })}>
                          {col.name}
                          <span className="ml-auto text-text-muted/50 font-mono text-[10px]">{col.dataType}</span>
                        </DropdownMenuItem>
                      ))}
                    </DropdownMenuContent>
                  </DropdownMenu>
                  <div className="flex-1" />
                  <span className="text-text-muted flex-shrink-0">{t('table.ascending')}</span>
                  <Switch checked={s.direction === 'asc'} onCheckedChange={(asc) => updateSort(i, { direction: asc ? 'asc' : 'desc' })} className="scale-75" />
                  <Button variant="ghost" size="sm" className="h-6 w-6 p-0" onClick={() => removeSort(i)}>
                    <X className="h-3 w-3" />
                  </Button>
                </div>
              )}
            </SortableRow>
          ))}
        </SortableContext>
      </DndContext>
      <div className="flex items-center gap-2">
        <DropdownMenu>
          <DropdownMenuTrigger asChild>
            <Button variant="outline" size="sm" className="h-7 text-xs gap-1">
              {t('table.addSort')}
              <ChevronDown className="h-3 w-3 opacity-50" />
            </Button>
          </DropdownMenuTrigger>
          <DropdownMenuContent className="max-h-56 overflow-y-auto">
            {columns.map((col) => (
              <DropdownMenuItem key={col.name} className="text-xs"
                onClick={() => setSorts([...sorts, { column: col.name, direction: 'asc' }])}>
                {col.name}
                <span className="ml-auto text-text-muted/50 font-mono text-[10px]">{col.dataType}</span>
              </DropdownMenuItem>
            ))}
          </DropdownMenuContent>
        </DropdownMenu>
        <div className="flex-1" />
        {sorts.length > 0 && (
          <Button variant="ghost" size="sm" className="h-7 text-xs text-destructive hover:text-destructive" onClick={onClear}>{t('table.removeSorts')}</Button>
        )}
        <Tip label="Ctrl+Enter"><Button size="sm" className="h-7 text-xs" onClick={onApply} disabled={sorts.length === 0}>{t('table.applySort')}</Button></Tip>
      </div>
    </div>
  )
}

// ── Clipboard / Export helpers ────────────────────
function rowsToCsv(rows: Record<string, unknown>[], columns: QueryColumn[]): string {
  const header = columns.map((c) => c.name).join(',')
  const body = rows.map((r) =>
    columns.map((c) => {
      const v = r[c.name]; if (v === null || v === undefined) return ''
      const s = typeof v === 'object' ? JSON.stringify(v) : String(v)
      return s.includes(',') || s.includes('"') || s.includes('\n') ? `"${s.replace(/"/g, '""')}"` : s
    }).join(',')
  ).join('\n')
  return `${header}\n${body}`
}
function rowsToJson(rows: Record<string, unknown>[], columns: QueryColumn[]): string {
  return JSON.stringify(rows.map((r) => Object.fromEntries(columns.map((c) => [c.name, r[c.name] ?? null]))), null, 2)
}
function downloadBlob(content: string, filename: string, mime: string) {
  const blob = new Blob([content], { type: mime }); const url = URL.createObjectURL(blob)
  const a = document.createElement('a'); a.href = url; a.download = filename; a.click(); URL.revokeObjectURL(url)
}

// ── Type-aware field ─────────────────────────────
function isDateOnly(dt: string) {
  return dt.toLowerCase() === 'date'
}
function isDateTime(dt: string) {
  const l = dt.toLowerCase()
  return l.includes('timestamp') || l === 'timestamptz' || l === 'datetime'
}
function isDateType(dt: string) {
  return isDateOnly(dt) || isDateTime(dt)
}
function isBoolType(dt: string) {
  const l = dt.toLowerCase()
  return l === 'boolean' || l === 'bool'
}
function isNumericType(dt: string) {
  const l = dt.toLowerCase()
  return ['integer', 'int', 'int2', 'int4', 'int8', 'smallint', 'bigint', 'serial', 'float4', 'float8', 'numeric', 'decimal', 'real', 'double precision', 'double', 'long'].includes(l)
}
function isTextType(dt: string) {
  const l = dt.toLowerCase()
  return l === 'text' || l === 'clob' || l.startsWith('tinytext') || l.startsWith('mediumtext') || l.startsWith('longtext') || l.startsWith('varchar') || l.startsWith('character varying') || l.startsWith('nvarchar')
}
function isUuidType(dt: string) {
  return dt.toLowerCase() === 'uuid'
}

function TypedField({ col, value, onChange }: { col: QueryColumn; value: string; onChange: (v: string) => void }) {
  const { t } = useI18n()
  const dt = col.dataType

  if (isBoolType(dt)) {
    const checked = value === 'true' || value === '1'
    return (
      <div className="flex items-center gap-2 h-8">
        <Switch checked={checked} onCheckedChange={(v) => onChange(v ? 'true' : 'false')} />
        <span className="text-xs text-text-muted">{checked ? 'true' : 'false'}</span>
      </div>
    )
  }

  if (isDateType(dt)) {
    let dateVal: Date | undefined
    let timeStr = '00:00:00'
    try {
      if (value) {
        dateVal = parseISO(value)
        if (isDateTime(dt) && value.includes('T')) {
          timeStr = value.split('T')[1]?.slice(0, 8) ?? '00:00:00'
        } else if (isDateTime(dt) && value.includes(' ')) {
          timeStr = value.split(' ')[1]?.slice(0, 8) ?? '00:00:00'
        }
      }
    } catch { /* ignore */ }

    const hasTime = isDateTime(dt)
    const displayFormat = hasTime ? 'dd/MM/yyyy HH:mm' : 'dd/MM/yyyy'

    return (
      <div className="flex items-center gap-2">
        <Popover>
          <PopoverTrigger asChild>
            <Button variant="outline" size="sm" className={cn('h-8 justify-start text-xs font-normal gap-2', hasTime ? 'flex-1' : 'w-full')}>
              <CalendarIcon className="h-3.5 w-3.5 text-text-muted" />
              {dateVal ? format(dateVal, displayFormat, { locale: fr }) : <span className="text-text-muted">{t('sheet.chooseDate')}</span>}
            </Button>
          </PopoverTrigger>
          <PopoverContent className="w-auto p-0" align="start">
            <Calendar
              mode="single"
              selected={dateVal}
              onSelect={(d) => {
                if (!d) return
                if (hasTime) onChange(`${format(d, 'yyyy-MM-dd')}T${timeStr}:00`)
                else onChange(format(d, 'yyyy-MM-dd'))
              }}
              locale={fr}
            />
          </PopoverContent>
        </Popover>
        {hasTime && (
          <Input
            type="time"
            step="1"
            value={timeStr}
            onChange={(e) => {
              const t = e.target.value || '00:00:00'
              const datePart = dateVal ? format(dateVal, 'yyyy-MM-dd') : format(new Date(), 'yyyy-MM-dd')
              onChange(`${datePart}T${t}`)
            }}
            className="h-8 w-28 text-xs appearance-none bg-background [&::-webkit-calendar-picker-indicator]:hidden [&::-webkit-calendar-picker-indicator]:appearance-none"
          />
        )}
      </div>
    )
  }

  if (isUuidType(dt)) {
    return (
      <div className="flex items-center gap-1.5">
        <Input value={value} onChange={(e) => onChange(e.target.value)} placeholder="NULL" className="h-8 text-xs font-mono flex-1" />
        <Tip label="Générer un UUID"><Button aria-label="Générer un UUID" type="button" variant="ghost" size="sm" className="h-8 w-8 p-0 flex-shrink-0 text-text-muted hover:text-foreground" onClick={() => onChange(uuid())}>
          <RefreshCcw className="h-3.5 w-3.5" />
        </Button></Tip>
      </div>
    )
  }

  if (isNumericType(dt)) {
    return <Input type="number" value={value} onChange={(e) => onChange(e.target.value)} placeholder="NULL" className="h-8 text-xs" />
  }

  if (isTextType(dt)) {
    return <textarea value={value} onChange={(e) => onChange(e.target.value)} placeholder="NULL" rows={4} className="w-full resize-y rounded-md border border-input bg-background px-3 py-2 text-xs placeholder:text-text-muted focus-visible:outline-none focus-visible:ring-1 focus-visible:ring-ring" />
  }

  return <Input value={value} onChange={(e) => onChange(e.target.value)} placeholder="NULL" className="h-8 text-xs" />
}

// ── Record Sheet (insert / edit) ─────────────────
/** Text shown in an editor for a cell: JSON for objects — String() gave "[object Object]". */
function cellText(v: unknown): string {
  if (v === null || v === undefined) return ''
  return typeof v === 'object' ? JSON.stringify(v) : String(v)
}

function RecordSheet({ open, mode, editRow, onClose, columns, driver, keys }: {
  open: boolean
  mode: 'row' | 'column' | 'csv' | 'edit'
  editRow?: Record<string, unknown>
  onClose: () => void
  columns: QueryColumn[]
  driver: DbDriver | undefined
  keys: QueryColumn[] | null
}) {
  const { t } = useI18n()
  const initialValues = useMemo(() => {
    if (mode === 'edit' && editRow) {
      return Object.fromEntries(columns.map((c) => [c.name, cellText(editRow[c.name])]))
    }
    if (mode === 'row') {
      return Object.fromEntries(columns.filter((c) => isUuidType(c.dataType)).map((c) => [c.name, uuid()]))
    }
    return {}
  }, [mode, editRow, columns])

  const [rowValues, setRowValues] = useState<Record<string, string>>(initialValues)
  const [colName, setColName] = useState('')
  const [colType, setColType] = useState('text')
  const [csvText, setCsvText] = useState('')
  const { tabs, activeTabId, activeConnectionId, reloadTab } = useEditorStore()
  const tab = tabs.find((t) => t.id === activeTabId)
  const tableName = tab?.kind === 'table' ? tab.name : ''
  const columnOf = (name: string): QueryColumn => columns.find((c) => c.name === name) ?? { name, dataType: 'text' }

  // Statements run outside the tab: the tab keeps its query (and its filters),
  // and is simply reloaded afterwards.
  const handleInsertRow = async () => {
    if (!activeConnectionId || !tableName) return
    const cols = Object.keys(rowValues).filter((k) => rowValues[k] !== '')
    if (cols.length === 0) return
    const sql = insertRowStatement(driver, tableName, cols.map((k) => ({ column: columnOf(k), value: rowValues[k]! })))
    if (await runStatement(activeConnectionId, sql)) return
    await reloadTab()
    setRowValues({}); onClose()
  }

  const handleUpdateRow = async () => {
    if (!activeConnectionId || !tableName || !editRow) return
    if (!keys) { toast.error(t('table.noPrimaryKey')); return }
    // Only the fields the user changed: rewriting every column turned JSON into
    // text and empty strings into NULL.
    const keyNames = new Set(keys.map((k) => k.name))
    const changes = columns
      .filter((c) => !keyNames.has(c.name) && (rowValues[c.name] ?? '') !== (initialValues[c.name] ?? ''))
      .map((c) => ({ column: c, value: rowValues[c.name] ? rowValues[c.name]! : null }))
    if (changes.length > 0) {
      // One UPDATE — or, on Redis, one command per changed field.
      for (const statement of updateRowStatements(driver, tableName, keys, editRow, changes)) {
        if (await runStatement(activeConnectionId, statement)) return
      }
      await reloadTab()
    }
    onClose()
  }

  const handleAddColumn = async () => {
    if (!activeConnectionId || !tableName || !colName.trim()) return
    // T-SQL writes `ADD name type`, without the COLUMN keyword.
    const add = driver === 'mssql' ? 'ADD' : 'ADD COLUMN'
    const sql = `ALTER TABLE ${tableRef(driver, tableName)} ${add} ${quoteIdent(driver, colName.trim())} ${colType}`
    if (await runStatement(activeConnectionId, sql)) return
    await reloadTab()
    setColName(''); onClose()
  }

  const handleImportCsv = async () => {
    if (!activeConnectionId || !tableName || !csvText.trim()) return
    const lines = csvText.trim().split('\n'); if (lines.length < 2) return
    const headers = lines[0]!.split(',').map((h) => h.trim())
    for (const line of lines.slice(1)) {
      const values = line.split(',').map((v, i) => {
        const text = v.trim()
        return { column: columnOf(headers[i] ?? ''), value: text === '' || text.toUpperCase() === 'NULL' ? 'NULL' : text }
      }).filter((v) => v.column.name)
      // Stop at the first failing line instead of hammering the database.
      if (await runStatement(activeConnectionId, insertRowStatement(driver, tableName, values))) break
    }
    await reloadTab()
    setCsvText(''); onClose()
  }

  const titles: Record<string, string> = { row: t('sheet.newRow'), column: t('sheet.newColumn'), csv: t('sheet.importCsv'), edit: t('sheet.editRecord') }

  return (
    <Sheet open={open} onOpenChange={(o) => !o && onClose()}>
      <SheetContent className="sm:max-w-md bg-card flex flex-col overflow-hidden">
        <SheetHeader><SheetTitle>{titles[mode]}</SheetTitle></SheetHeader>
        <div className="mt-4 flex-1 overflow-y-auto px-3 space-y-3">
          {(mode === 'row' || mode === 'edit') && (
            <div className="space-y-3">
              {/* Redis key rows: type and size are computed, never written. */}
              {columns.filter((col) => !isRedis(driver) || ['key', 'ttl', 'value'].includes(col.name)).map((col) => (
                <div key={col.name} className="space-y-1">
                  <Label className="text-xs">{col.name} <span className="text-text-muted/50 font-mono">{col.dataType}</span></Label>
                  <TypedField col={{ ...col, dataType: editorDataType(driver, col.dataType) }} value={rowValues[col.name] ?? ''} onChange={(v) => setRowValues((p) => ({ ...p, [col.name]: v }))} />
                </div>
              ))}
            </div>
          )}
          {mode === 'column' && (
            <div className="space-y-2">
              <div className="space-y-1"><Label className="text-xs">{t('sheet.columnName')}</Label><Input value={colName} onChange={(e) => setColName(e.target.value)} className="h-8 text-xs" /></div>
              <div className="space-y-1"><Label className="text-xs">{t('sheet.columnType')}</Label><Input value={colType} onChange={(e) => setColType(e.target.value)} placeholder="text" className="h-8 text-xs" /></div>
            </div>
          )}
          {mode === 'csv' && (
            <div className="space-y-1">
              <Label className="text-xs">{t('sheet.csvHint')}</Label>
              <textarea value={csvText} onChange={(e) => setCsvText(e.target.value)}
                placeholder={"name,email,age\nAlice,alice@example.com,30\nBob,bob@example.com,25"}
                className="w-full h-40 rounded-md border border-border-subtle bg-surface-overlay p-2 text-xs font-mono resize-none focus:outline-none focus:ring-1 focus:ring-ring" />
            </div>
          )}
        </div>
        <SheetFooter>
          <Button variant="ghost" size="sm" onClick={onClose}>{t('sheet.cancel')}</Button>
          {mode === 'row' && <Button size="sm" onClick={handleInsertRow}>{t('sheet.insertRow')}</Button>}
          {mode === 'edit' && <Button size="sm" onClick={handleUpdateRow}>{t('sheet.save')}</Button>}
          {mode === 'column' && <Button size="sm" onClick={handleAddColumn} disabled={!colName.trim()}>{t('sheet.addColumn')}</Button>}
          {mode === 'csv' && <Button size="sm" onClick={handleImportCsv} disabled={!csvText.trim()}>{t('sheet.import')}</Button>}
        </SheetFooter>
      </SheetContent>
    </Sheet>
  )
}

// ── Main component ───────────────────────────────
export function ResultsTable({ onOpenCopilot }: { onOpenCopilot?: () => void }) {
  const { t, locale } = useI18n()
  const { data: copilotInfo } = useCopilotInfo()
  const [fixing, setFixing] = useState(false)
  const [fixProposal, setFixProposal] = useState<(FixProposal & { tabId: string }) | null>(null)
  const { tabs, activeTabId, activeConnectionId, connectionDrivers, goToPage, setResultPageSize, reloadTab, sortByColumn, sortByMulti, executeQuery, executeSql, pendingCsvImport, setPendingCsvImport, setTabFilters } = useEditorStore()
  const tab = tabs.find((t) => t.id === activeTabId)
  const result = tab?.result
  const isTableMode = tab?.kind === 'table'
  const tableName = isTableMode ? tab.name : ''
  const driver = activeConnectionId ? connectionDrivers[activeConnectionId] : undefined
  const { status, columns, rows, rowCount, totalCount, page, pageSize, durationMs, error, sortBy } =
    result ?? { status: 'idle' as const, columns: [], rows: [], rowCount: 0, totalCount: null, page: 0, pageSize: 100, durationMs: 0, error: null, guardrail: null, sortBy: null, sortMulti: [] }

  const total = totalCount ?? rowCount
  const totalPages = Math.max(1, Math.ceil(total / pageSize))

  // Rows are identified by the primary key declared in the schema (same query
  // as the schema browser, so usually already cached).
  const activeDatabase = useEditorStore((s) => s.activeDatabase)
  const planEntry = usePlanStore((s) => s.byTab[activeTabId])
  // Running the query brings the results back in front of its plan.
  useEffect(() => {
    if (status === 'running') usePlanStore.getState().close(activeTabId)
  }, [status, activeTabId])
  const { data: schemaData } = useQuery({
    ...schemaQuery(activeConnectionId, activeDatabase),
    enabled: !!activeConnectionId && isTableMode,
    staleTime: 5 * 60 * 1000,
    retry: 1,
  })
  const keys = useMemo(
    () => (isTableMode ? keyColumns(driver, tableName, columns, schemaData?.tables) : null),
    [isTableMode, driver, tableName, columns, schemaData],
  )

  // ── Per-tab persistent local state ──────
  const getTabState = (): TabLocalState => {
    if (!activeTabId) return defaultTabState()
    if (!_tabStates.has(activeTabId)) {
      // Seed from persisted store data on first access
      _tabStates.set(activeTabId, {
        ...defaultTabState(),
        filters: tab?.filters ?? [],
        sorts: result?.sortMulti ?? [],
      })
    }
    return _tabStates.get(activeTabId)!
  }
  const setTabState = (patch: Partial<TabLocalState>) => {
    const cur = getTabState()
    _tabStates.set(activeTabId, { ...cur, ...patch })
    // Force re-render
    setRenderKey((k) => k + 1)
  }
  const [, setRenderKey] = useState(0)

  const ts = getTabState()
  const { showFilter, showSort, filters, sorts, selected, colWidths, colOrder, pinnedCols, hiddenCols } = ts

  // Sync store sortMulti → local sorts (when header clicks change sortMulti)
  const storeSortMulti = result?.sortMulti ?? []
  const prevSortMultiRef = useRef(storeSortMulti)
  if (storeSortMulti !== prevSortMultiRef.current && JSON.stringify(storeSortMulti) !== JSON.stringify(sorts)) {
    prevSortMultiRef.current = storeSortMulti
    setTabState({ sorts: storeSortMulti })
  }

  const getColWidth = (name: string) => colWidths[name] ?? DEFAULT_COL_W
  const handleResize = useCallback((colName: string, delta: number) => {
    setTabState({ colWidths: { ...getTabState().colWidths, [colName]: Math.max(MIN_COL_W, (getTabState().colWidths[colName] ?? DEFAULT_COL_W) + delta) } })
  // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [activeTabId])

  const fitColWidth = useCallback((colName: string) => {
    const canvas = document.createElement('canvas')
    const ctx = canvas.getContext('2d')
    if (!ctx) return
    ctx.font = '12px monospace'
    const col = columns.find((c) => c.name === colName)
    let maxW = ctx.measureText((col?.name ?? colName) + '  ' + (col?.dataType ?? '')).width + 56
    for (const row of rows) {
      const val = row[colName]
      const str = val === null ? 'NULL' : val === undefined ? '' : typeof val === 'object' ? JSON.stringify(val) : String(val)
      maxW = Math.max(maxW, ctx.measureText(str).width + 24)
    }
    setTabState({ colWidths: { ...getTabState().colWidths, [colName]: Math.max(MIN_COL_W, Math.min(600, Math.ceil(maxW))) } })
  // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [columns, rows, activeTabId])

  const togglePin = useCallback((colName: string) => {
    const ts = getTabState()
    const next = ts.pinnedCols.includes(colName)
      ? ts.pinnedCols.filter((c) => c !== colName)
      : [...ts.pinnedCols, colName]
    setTabState({ pinnedCols: next })
  // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [activeTabId])

  const hideCol = useCallback((colName: string) => {
    const ts = getTabState()
    setTabState({ hiddenCols: [...ts.hiddenCols, colName], pinnedCols: ts.pinnedCols.filter((c) => c !== colName) })
  // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [activeTabId])

  const baseColumns = colOrder
    ? colOrder.map((name) => columns.find((c) => c.name === name)).filter(Boolean) as QueryColumn[]
    : columns
  const visibleColumns = baseColumns.filter((c) => !hiddenCols.includes(c.name))
  const orderedColumns = [
    ...visibleColumns.filter((c) => pinnedCols.includes(c.name)),
    ...visibleColumns.filter((c) => !pinnedCols.includes(c.name)),
  ]

  // Reset colOrder when columns change
  const colKey = columns.map((c) => c.name).join(',')
  const prevColKey = useRef(colKey)
  if (colKey !== prevColKey.current) { prevColKey.current = colKey; if (colOrder) setTabState({ colOrder: null }) }

  const sensors = useSensors(useSensor(PointerSensor, { activationConstraint: { distance: 5 } }))
  const handleDragEnd = useCallback((e: DragEndEvent) => {
    const { active, over } = e; if (!over || active.id === over.id) return
    const current = getTabState().colOrder ?? columns.map((c) => c.name)
    const fromIdx = current.indexOf(String(active.id)); const toIdx = current.indexOf(String(over.id))
    if (fromIdx === -1 || toIdx === -1) return
    const next = [...current]; const [moved] = next.splice(fromIdx, 1); next.splice(toIdx, 0, moved!)
    setTabState({ colOrder: next })
  // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [activeTabId, columns])

  const allSelected = rows.length > 0 && selected.size === rows.length
  const someSelected = selected.size > 0
  const toggleRow = useCallback((i: number) => {
    const s = new Set(getTabState().selected); s.has(i) ? s.delete(i) : s.add(i); setTabState({ selected: s })
  // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [activeTabId])
  const toggleAll = useCallback(() => {
    setTabState({ selected: allSelected ? new Set() : new Set(rows.map((_, i) => i)) })
  // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [activeTabId, allSelected, rows])

  // Reset selection on data change
  const rowsRef = useRef(rows)
  if (rows !== rowsRef.current) { rowsRef.current = rows; if (selected.size > 0) setTabState({ selected: new Set() }) }

  const [sheetState, setSheetState] = useState<{ mode: 'row' | 'column' | 'csv' | 'edit'; editRow?: Record<string, unknown> } | null>(null)

  useEffect(() => {
    if (pendingCsvImport && pendingCsvImport === tableName) {
      setSheetState({ mode: 'csv' })
      setPendingCsvImport(null)
    }
  // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [pendingCsvImport, tableName])

  // ── Inline cell editing ─────────────────
  const [editingCell, setEditingCell] = useState<CellRef | null>(null)
  const [editValue, setEditValue] = useState('')
  const [selectedCells, setSelectedCells] = useState<Set<string>>(new Set()) // "rowIdx:colName"
  const cellKey = (r: number, c: string) => `${r}:${c}`
  const [deleteConfirmRow, setDeleteConfirmRow] = useState<Record<string, unknown> | null>(null)
  const [deleteMultiConfirm, setDeleteMultiConfirm] = useState<{ count: number; action: () => Promise<void> } | null>(null)
  const [ctxCell, setCtxCell] = useState<{ row: Record<string, unknown>; colName: string } | null>(null)

  // ── Apply filter → build WHERE ──────────
  const startEditing = useCallback((rowIdx: number, colName: string) => {
    if (!isTableMode || !isCellEditable(driver, rows[rowIdx] ?? {}, colName)) return
    setEditingCell({ rowIdx, colName })
    setEditValue(cellText(rows[rowIdx]?.[colName]))
  }, [isTableMode, rows, driver])

  const commitEdit = useCallback(async () => {
    if (!editingCell || !tableName || !activeConnectionId) return
    const { rowIdx, colName } = editingCell
    const row = rows[rowIdx]
    if (!row) return

    // Check if value actually changed
    if (editValue === cellText(row[colName])) {
      setEditingCell(null)
      return
    }

    if (!keys) {
      toast.error(t('table.noPrimaryKey'))
      setEditingCell(null)
      return
    }
    const newVal = editValue === '' ? null : editValue

    // Collect all rows to update: the edited cell + all selected cells
    const rowIndicesToUpdate = new Set([rowIdx])
    for (const key of selectedCells) {
      const [ri] = key.split(':')
      rowIndicesToUpdate.add(parseInt(ri!, 10))
    }

    for (const ri of rowIndicesToUpdate) {
      const r = rows[ri]
      if (!r) continue
      // For the edited cell's column, apply new value; for other columns in selected cells, also apply
      const colsForRow = ri === rowIdx
        ? [colName]
        : Array.from(selectedCells).filter((k) => k.startsWith(`${ri}:`)).map((k) => k.split(':')[1]!)
      for (const cn of colsForRow) {
        if (!isCellEditable(driver, r, cn)) continue
        const column = columns.find((c) => c.name === cn) ?? { name: cn, dataType: 'text' }
        await runStatement(activeConnectionId, updateCellStatement(driver, tableName, keys, r, column, newVal))
      }
    }

    setEditingCell(null)
    setSelectedCells(new Set())
    await reloadTab()
  // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [editingCell, editValue, tableName, activeConnectionId, rows, columns, selectedCells, reloadTab, keys, driver])

  const cancelEdit = useCallback(() => {
    setEditingCell(null)
  }, [])

  /** Writes one value (null = NULL) into every selected cell, row by row. */
  const writeSelectedCells = useCallback(async (value: string | null) => {
    if (!isTableMode || !tableName || !activeConnectionId || selectedCells.size === 0 || editingCell) return
    if (!keys) { toast.error(t('table.noPrimaryKey')); return }
    for (const key of selectedCells) {
      const sep = key.indexOf(':')
      const row = rows[parseInt(key.slice(0, sep), 10)]
      const colName = key.slice(sep + 1)
      if (!row || !colName || !isCellEditable(driver, row, colName)) continue
      const column = columns.find((c) => c.name === colName) ?? { name: colName, dataType: 'text' }
      await runStatement(activeConnectionId, updateCellStatement(driver, tableName, keys, row, column, value))
    }
    setSelectedCells(new Set())
    await reloadTab()
  // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [isTableMode, tableName, activeConnectionId, selectedCells, editingCell, columns, rows, reloadTab, keys, driver])

  const setNullSelectedCells = useCallback(() => writeSelectedCells(null), [writeSelectedCells])
  const pasteToSelectedCells = useCallback((value: string) => writeSelectedCells(value === '' ? null : value), [writeSelectedCells])

  const anchorCellRef = useRef<CellRef | null>(null)
  const cursorCellRef = useRef<CellRef | null>(null)
  const isDraggingRef = useRef(false)

  const selectRect = useCallback((anchor: CellRef, rowIdx: number, colName: string) => {
    const colNames = orderedColumns.map((c) => c.name)
    const colIdx1 = colNames.indexOf(anchor.colName)
    const colIdx2 = colNames.indexOf(colName)
    const minRow = Math.min(anchor.rowIdx, rowIdx)
    const maxRow = Math.max(anchor.rowIdx, rowIdx)
    const minCol = Math.min(colIdx1, colIdx2)
    const maxCol = Math.max(colIdx1, colIdx2)
    const next = new Set<string>()
    for (let r = minRow; r <= maxRow; r++) {
      for (let c = minCol; c <= maxCol; c++) {
        next.add(cellKey(r, colNames[c]!))
      }
    }
    return next
  }, [orderedColumns])

  useEffect(() => {
    const NAV_KEYS = ['ArrowUp', 'ArrowDown', 'ArrowLeft', 'ArrowRight', 'Home', 'End', 'PageUp', 'PageDown']
    const handler = (e: KeyboardEvent) => {
      if (editingCell || e.defaultPrevented) return
      // Delete in a filter field or in the record sheet used to set the selected
      // cells to NULL in the database, and Ctrl+V pasted into them.
      const target = e.target as HTMLElement | null
      if (target?.closest('input, textarea, select, [contenteditable="true"], [role="dialog"], .cm-editor')) return

      // Ctrl+A: select all cells
      if ((e.ctrlKey || e.metaKey) && e.key === 'a') {
        if (orderedColumns.length === 0 || rows.length === 0) return
        e.preventDefault()
        const firstCol = orderedColumns[0]!.name
        const lastCol = orderedColumns[orderedColumns.length - 1]!.name
        anchorCellRef.current = { rowIdx: 0, colName: firstCol }
        cursorCellRef.current = { rowIdx: rows.length - 1, colName: lastCol }
        setSelectedCells(selectRect({ rowIdx: 0, colName: firstCol }, rows.length - 1, lastCol))
        return
      }

      if (isTableMode && e.key === 'Delete' && selectedCells.size > 0) {
        e.preventDefault()
        void setNullSelectedCells()
        return
      }

      // Ctrl+C: copy selected cells as TSV grid
      if ((e.ctrlKey || e.metaKey) && e.key === 'c' && selectedCells.size > 0) {
        e.preventDefault()
        const colNames = orderedColumns.map((c) => c.name)
        const cellEntries = [...selectedCells].map((key) => {
          const sep = key.indexOf(':')
          return { rowIdx: parseInt(key.slice(0, sep), 10), colName: key.slice(sep + 1) }
        })
        const rowIdxs = [...new Set(cellEntries.map((c) => c.rowIdx))].sort((a, b) => a - b)
        const colSet = new Set(cellEntries.map((c) => c.colName))
        const colIdxs = colNames.map((_, i) => i).filter((i) => colSet.has(colNames[i]!))
        const text = rowIdxs.map((r) =>
          colIdxs.map((ci) => {
            const val = rows[r]?.[colNames[ci]!]
            return val === null || val === undefined ? '' : String(val)
          }).join('\t')
        ).join('\n')
        void copyText(text)
        return
      }

      if (selectedCells.size === 0 && !anchorCellRef.current) return

      if (!NAV_KEYS.includes(e.key)) return

      const anchor = anchorCellRef.current
      if (!anchor) return

      const colNames = orderedColumns.map((c) => c.name)
      const maxRow = rows.length - 1
      const maxCol = colNames.length - 1

      // With Shift: move cursor from its current position, keep anchor fixed
      // Without Shift: move both anchor and cursor together
      const from = e.shiftKey ? (cursorCellRef.current ?? anchor) : anchor
      const fromColIdx = colNames.indexOf(from.colName)
      if (fromColIdx < 0) return

      let newRow = from.rowIdx
      let newColIdx = fromColIdx

      e.preventDefault()
      switch (e.key) {
        case 'ArrowUp':    newRow = Math.max(0, newRow - 1); break
        case 'ArrowDown':  newRow = Math.min(maxRow, newRow + 1); break
        case 'ArrowLeft':  newColIdx = Math.max(0, newColIdx - 1); break
        case 'ArrowRight': newColIdx = Math.min(maxCol, newColIdx + 1); break
        case 'Home':  newColIdx = 0; if (e.ctrlKey) newRow = 0; break
        case 'End':   newColIdx = maxCol; if (e.ctrlKey) newRow = maxRow; break
        case 'PageUp':   newRow = Math.max(0, newRow - pageSize); break
        case 'PageDown': newRow = Math.min(maxRow, newRow + pageSize); break
      }

      const newColName = colNames[newColIdx]!
      cursorCellRef.current = { rowIdx: newRow, colName: newColName }

      if (e.shiftKey) {
        setSelectedCells(selectRect(anchor, newRow, newColName))
      } else {
        anchorCellRef.current = { rowIdx: newRow, colName: newColName }
        setSelectedCells(new Set([cellKey(newRow, newColName)]))
      }

      requestAnimationFrame(() => {
        document.querySelector(`[data-cell-key="${newRow}:${newColName}"]`)
          ?.scrollIntoView({ block: 'nearest', inline: 'nearest' })
      })
    }
    // Ctrl+V: paste clipboard value to selected cells (table mode only). Uses the
    // native paste event rather than navigator.clipboard.readText, which is
    // unavailable over plain HTTP.
    const pasteHandler = (e: ClipboardEvent) => {
      if (editingCell || !isTableMode || selectedCells.size === 0) return
      const target = e.target as HTMLElement | null
      if (target?.closest('input, textarea, select, [contenteditable="true"], [role="dialog"], .cm-editor')) return
      e.preventDefault()
      pasteToSelectedCells(e.clipboardData?.getData('text/plain') ?? '')
    }
    window.addEventListener('keydown', handler)
    window.addEventListener('paste', pasteHandler)
    return () => {
      window.removeEventListener('keydown', handler)
      window.removeEventListener('paste', pasteHandler)
    }
  // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [isTableMode, editingCell, rows, orderedColumns, pageSize, selectedCells, setNullSelectedCells, pasteToSelectedCells])

  const handleCellMouseDown = useCallback((rowIdx: number, colName: string, e: React.MouseEvent) => {
    if (e.button !== 0) return
    e.preventDefault()
    isDraggingRef.current = true

    if (e.shiftKey && anchorCellRef.current) {
      setSelectedCells(selectRect(anchorCellRef.current, rowIdx, colName))
    } else if (e.ctrlKey || e.metaKey) {
      anchorCellRef.current = { rowIdx, colName }
      const key = cellKey(rowIdx, colName)
      setSelectedCells((prev) => {
        const next = new Set(prev)
        next.has(key) ? next.delete(key) : next.add(key)
        return next
      })
    } else {
      anchorCellRef.current = { rowIdx, colName }
      cursorCellRef.current = { rowIdx, colName }
      setSelectedCells(new Set([cellKey(rowIdx, colName)]))
    }
  }, [selectRect])

  const handleCellMouseEnter = useCallback((rowIdx: number, colName: string) => {
    if (!isDraggingRef.current || !anchorCellRef.current) return
    setSelectedCells(selectRect(anchorCellRef.current, rowIdx, colName))
  }, [selectRect])


  const filterHistory = activeConnectionId && tableName ? filterHistoryKey(activeConnectionId, activeDatabase, tableName) : null
  const handleApplyFilter = useCallback((rows: FilterRow[]) => {
    if (!tableName) return
    const sql = filteredTableQuery(driver, tableName, rows, columns)
    setTabFilters(rows)
    setTabState({ filters: rows, filterText: null, showFilter: false })
    if (filterHistory) recordFilterHistory(filterHistory, { text: filtersToText(driver, rows, columns), filters: rows, at: Date.now() })
    useEditorStore.getState().setSql(sql)
    // A clause typed as text goes through the guardrail like any query.
    void executeQuery(!isRawFilter(rows))
  // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [tableName, executeQuery, activeTabId, setTabFilters, driver, columns, filterHistory])

  // ── Apply multi-sort ────────────────────
  const handleApplySort = useCallback(() => {
    if (sorts.length === 0) return
    void sortByMulti(sorts)
    setTabState({ showSort: false })
  // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [sorts, sortByMulti, activeTabId])

  // ── Selection actions ───────────────────
  const selectedRows = useMemo(() => Array.from(selected).map((i) => rows[i]!), [selected, rows])
  const handleDeleteSelected = useCallback(async () => {
    if (!tableName || !activeConnectionId || selectedRows.length === 0) return
    if (!keys) { toast.error(t('table.noPrimaryKey')); return }
    if (await runStatement(activeConnectionId, deleteRowsStatement(driver, tableName, keys, selectedRows))) return
    await reloadTab()
    setTabState({ selected: new Set() })
  // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [tableName, selectedRows, keys, driver, activeConnectionId, reloadTab, activeTabId])

  const handleCopy = useCallback((fmt: 'csv' | 'json' | 'sql') => {
    const data = selectedRows.length > 0 ? selectedRows : rows
    const text = fmt === 'csv' ? rowsToCsv(data, orderedColumns) : fmt === 'json' ? rowsToJson(data, orderedColumns) : exportAsStatements(driver, tableName || 'table', data, orderedColumns)
    copyText(text)
  }, [selectedRows, rows, orderedColumns, tableName, driver])

  const handleExport = useCallback((fmt: 'csv' | 'json' | 'sql') => {
    const data = selectedRows.length > 0 ? selectedRows : rows; const name = tableName || 'export'
    if (fmt === 'csv') downloadBlob(rowsToCsv(data, orderedColumns), `${name}.csv`, 'text/csv')
    else if (fmt === 'json') downloadBlob(rowsToJson(data, orderedColumns), `${name}.json`, 'application/json')
    else if (isMongo(driver)) downloadBlob(exportAsStatements(driver, name, data, orderedColumns), `${name}.js`, 'text/javascript')
    else if (isRedis(driver)) downloadBlob(exportAsStatements(driver, name, data, orderedColumns), `${name.replace(/[:*?]/g, '_')}.redis`, 'text/plain')
    else downloadBlob(exportAsStatements(driver, name, data, orderedColumns), `${name}.sql`, 'text/sql')
  }, [selectedRows, rows, orderedColumns, tableName, driver])

  const checkboxColW = isTableMode ? 36 : 48
  const totalWidth = checkboxColW + orderedColumns.reduce((sum, col) => sum + getColWidth(col.name), 0)

  // Sticky left offsets for pinned columns (header + cells)
  const pinnedLeftOffsets = (() => {
    const offsets: Record<string, number> = {}
    let left = checkboxColW
    for (const col of orderedColumns) {
      if (pinnedCols.includes(col.name)) { offsets[col.name] = left; left += getColWidth(col.name) }
    }
    return offsets
  })()

  // ── Execution plan (replaces the grid until closed) ──────
  if (planEntry) return <PlanView tabId={activeTabId} entry={planEntry} driver={driver} />

  // ── Empty / loading / error states ──────
  if (status === 'idle' && rows.length === 0) {
    return (
      <div className="flex flex-col h-full bg-background">
        <ResultsPanelTabs />
        <div className="flex flex-col items-center justify-center flex-1 gap-2 text-text-muted">
          <TableIcon className="h-8 w-8 opacity-20" /><span className="text-xs">{t('editor.resultsHere')}</span>
          <span className="text-[11px] text-text-muted/60">{t('editor.ctrlEnter')}</span>
        </div>
      </div>
    )
  }
  if (status === 'running' && rows.length === 0) {
    return (
      <div className="flex flex-col h-full bg-background">
        <ResultsPanelTabs />
        <RunningState label={t('editor.running')} />
      </div>
    )
  }
  if (status === 'error') {
    const canFix = !!activeConnectionId && !!error && !!copilotInfo?.enabled && tab?.kind === 'query'
    const startFix = async () => {
      if (!activeConnectionId || !error || !tab) return
      const original = (result?.executedSql ?? tab.sql).trim()
      setFixing(true)
      try {
        const fix = await fixQuery({ connectionId: activeConnectionId, database: activeDatabase ?? undefined, sql: original, error, locale })
        setFixProposal({ tabId: tab.id, original, sql: fix.sql, explanation: fix.explanation })
      } catch (e) {
        toast.error(t('copilot.fix.failed', { error: e instanceof Error ? e.message : String(e) }))
      } finally {
        setFixing(false)
      }
    }
    const applyFix = (run: boolean) => {
      if (!fixProposal) return
      useCopilotAssist.getState().applyFix(fixProposal.original, fixProposal.sql)
      setFixProposal(null)
      if (run) void executeSql(fixProposal.sql, { force: false })
    }
    return (
      <div className="flex flex-col h-full bg-background">
        <ResultsPanelTabs />
        <div className="flex flex-col items-center justify-center flex-1 gap-3 px-6">
          <div className="flex items-center gap-2">
            <AlertCircle className="h-4 w-4 text-destructive flex-shrink-0" />
            <span className="text-xs text-destructive">{error ?? t('results.error')}</span>
          </div>
          <div className="flex items-center gap-2">
          {canFix && (
            <Tip label={t('copilot.fix.tooltip')}>
              <Button size="sm" className="h-7 gap-1.5 text-xs" disabled={fixing} onClick={() => void startFix()}>
                {fixing ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <Wand2 className="h-3.5 w-3.5" />}
                {fixing ? t('copilot.fix.loading') : t('copilot.fix.button')}
              </Button>
            </Tip>
          )}
          {activeConnectionId && error && copilotInfo?.enabled && (
            <button
              className="flex items-center gap-1.5 px-3 py-1.5 rounded-md text-xs text-primary hover:bg-primary/10 transition-colors border border-primary/20"
              onClick={() => {
                const sql = result?.executedSql ?? tab?.sql ?? ''
                const message = t('copilot.explainError.prompt', { sql, error })
                explainError(activeConnectionId, message)
                onOpenCopilot?.()
              }}
            >
              <Sparkles className="h-3.5 w-3.5" />
              {t('copilot.explainError.button')}
            </button>
          )}
          </div>
        </div>
        <FixDialog
          proposal={fixProposal?.tabId === activeTabId ? fixProposal : null}
          onClose={() => setFixProposal(null)}
          onApply={applyFix}
        />
      </div>
    )
  }

  // INSERT / UPDATE / DELETE success — no columns/rows returned
  if (status === 'done' && columns.length === 0 && rows.length === 0) {
    return (
      <div className="flex flex-col h-full bg-background">
        <ResultsPanelTabs />
        <div className="flex flex-col items-center justify-center flex-1 gap-2">
          <CheckCircle2 className="h-8 w-8 text-success opacity-40" />
          <span className="text-sm text-muted-foreground">
            {t('results.success')}
          </span>
          <span className="text-xs text-text-muted tabular-nums">
            {rowCount} {rowCount !== 1 ? t('results.affected_plural') : t('results.affected')} · {durationMs} ms
          </span>
        </div>
      </div>
    )
  }

  return (
    <div className="flex flex-col h-full bg-background overflow-hidden">
      {/* Status / Action bar */}
      <div className="flex items-center gap-2 h-8 px-3 border-b border-border-subtle bg-surface flex-shrink-0">
        <ResultsPanelTabs variant="inline" />
        {isTableMode && someSelected ? (<>
          <Button variant="outline" size="sm" className="h-6 text-xs gap-1 text-destructive border-destructive/30 hover:bg-destructive/10" onClick={() => setDeleteMultiConfirm({ count: selected.size, action: handleDeleteSelected })}>
            <Trash2 className="h-3 w-3" />{t('sel.delete')} {selected.size} {selected.size !== 1 ? t('sel.deleteLines') : t('sel.deleteLine')}
          </Button>
          <DropdownMenu>
            <DropdownMenuTrigger asChild><Button variant="outline" size="sm" className="h-6 text-xs gap-1"><Copy className="h-3 w-3" />{t('sel.copy')}<ChevronDown className="h-3 w-3 opacity-50" /></Button></DropdownMenuTrigger>
            <DropdownMenuContent>
              <DropdownMenuItem className="text-xs" onClick={() => handleCopy('csv')}>{t('sel.copyAsCsv')}</DropdownMenuItem>
              <DropdownMenuItem className="text-xs" onClick={() => handleCopy('json')}>{t('sel.copyAsJson')}</DropdownMenuItem>
              <DropdownMenuItem className="text-xs" onClick={() => handleCopy('sql')}>{isMongo(driver) ? t('sel.copyAsMongo') : isRedis(driver) ? t('sel.copyAsRedis') : t('sel.copyAsSql')}</DropdownMenuItem>
            </DropdownMenuContent>
          </DropdownMenu>
          <DropdownMenu>
            <DropdownMenuTrigger asChild><Button variant="outline" size="sm" className="h-6 text-xs gap-1"><Download className="h-3 w-3" />{t('sel.export')}<ChevronDown className="h-3 w-3 opacity-50" /></Button></DropdownMenuTrigger>
            <DropdownMenuContent>
              <DropdownMenuItem className="text-xs" onClick={() => handleExport('csv')}>{t('sel.exportAsCsv')}</DropdownMenuItem>
              <DropdownMenuItem className="text-xs" onClick={() => handleExport('json')}>{t('sel.exportAsJson')}</DropdownMenuItem>
              <DropdownMenuItem className="text-xs" onClick={() => handleExport('sql')}>{isMongo(driver) ? t('sel.exportAsMongo') : isRedis(driver) ? t('sel.exportAsRedis') : t('sel.exportAsSql')}</DropdownMenuItem>
            </DropdownMenuContent>
          </DropdownMenu>
        </>) : (<>
          {status === 'done' && (<>
            <CheckCircle2 className="h-3 w-3 text-success flex-shrink-0" />
            <span className="text-[11px] text-muted-foreground tabular-nums">{(totalCount ?? rowCount).toLocaleString('fr-FR')} {(totalCount ?? rowCount) !== 1 ? t('results.lines_plural') : t('results.lines')}</span>
            <span className="text-[11px] text-text-muted tabular-nums">{durationMs} ms</span>
          </>)}
          {status === 'running' && (<div className="flex items-center gap-2 text-[11px] text-muted-foreground"><Loader2 className="h-3 w-3 animate-spin" /><span className="tabular-nums">{rows.length} {t('editor.rowsReceived')}</span></div>)}
          {status === 'done' && (
            <div className="ml-auto flex items-center gap-1">
              {hiddenCols.length > 0 && (
                <DropdownMenu>
                  <DropdownMenuTrigger asChild>
                    <Button variant="ghost" size="sm" className="h-6 text-xs gap-1 text-muted-foreground">
                      <Eye className="h-3 w-3" />{t('col.showHidden', { count: String(hiddenCols.length) })}
                    </Button>
                  </DropdownMenuTrigger>
                  <DropdownMenuContent align="end" className="w-48">
                    {columns.filter((c) => hiddenCols.includes(c.name)).map((c) => (
                      <DropdownMenuItem key={c.name} className="gap-2 text-xs"
                        onClick={() => setTabState({ hiddenCols: getTabState().hiddenCols.filter((h) => h !== c.name) })}>
                        <Eye className="h-3.5 w-3.5" />{c.name}
                      </DropdownMenuItem>
                    ))}
                    {hiddenCols.length > 1 && (<>
                      <div className="h-px bg-border mx-1 my-1" />
                      <DropdownMenuItem className="gap-2 text-xs text-muted-foreground"
                        onClick={() => setTabState({ hiddenCols: [] })}>
                        <Eye className="h-3.5 w-3.5" />{t('col.showAll')}
                      </DropdownMenuItem>
                    </>)}
                  </DropdownMenuContent>
                </DropdownMenu>
              )}
              {isTableMode && (
                <Button variant={showFilter ? 'default' : 'ghost'} size="sm" className="h-6 text-xs gap-1"
                  onClick={() => setTabState({ showFilter: !showFilter, showSort: false })}>
                  <Filter className="h-3 w-3" />{t('table.filter')}
                  {filters.length > 0 && <span className="ml-0.5 bg-primary/20 text-primary rounded px-1 text-[10px]">{filters.length}</span>}
                </Button>
              )}
              <Button variant={showSort ? 'default' : 'ghost'} size="sm" className="h-6 text-xs gap-1"
                onClick={() => setTabState({ showSort: !showSort, showFilter: false })}>
                <ArrowDownUp className="h-3 w-3" />{t('table.sort')}
                {sorts.length > 0 && <span className="ml-0.5 bg-primary/20 text-primary rounded px-1 text-[10px]">{sorts.length}</span>}
              </Button>
              {supportsPlan(driver) ? <ExplainButton /> : driverCaps(driver).explain && (() => {
                const current = (result?.executedSql ?? tab?.sql ?? '').trim()
                const explain = explainToggle(driver, current)
                return (
                  <Button
                    variant={explain.explaining ? 'default' : 'ghost'}
                    size="sm"
                    className="h-6 text-xs gap-1"
                    onClick={() => {
                      // Not forced: EXPLAIN ANALYZE of a write still asks for confirmation.
                      if (current && explain.next) void executeSql(explain.next, { force: false })
                    }}
                  >
                    <ScanSearch className="h-3 w-3" />{t('results.explain')}
                  </Button>
                )
              })()}
              {isTableMode && (<>
                <div className="w-px h-4 bg-border-subtle mx-1" />
                <DropdownMenu>
                  <DropdownMenuTrigger asChild>
                    <Button variant="ghost" size="sm" className="h-6 text-xs gap-1"><Plus className="h-3 w-3" />{t('table.insert')}<ChevronDown className="h-3 w-3 opacity-50" /></Button>
                  </DropdownMenuTrigger>
                  <DropdownMenuContent>
                    <DropdownMenuItem className="text-xs gap-2" onClick={() => setSheetState({ mode: 'row' })}><ListPlus className="h-3.5 w-3.5" />{t('table.insertRow')}</DropdownMenuItem>
                    {driverCaps(driver).csvImport && (
                      <DropdownMenuItem className="text-xs gap-2" onClick={() => setSheetState({ mode: 'csv' })}><Upload className="h-3.5 w-3.5" />{t('table.importCsv')}</DropdownMenuItem>
                    )}
                  </DropdownMenuContent>
                </DropdownMenu>
              </>)}
            </div>
          )}
        </>)}
      </div>

      {/* Filter panel */}
      {isTableMode && showFilter && (
        <FilterPanel driver={driver} columns={columns} filters={filters}
          setFilters={(f) => setTabState({ filters: f })}
          textMode={ts.filterTextMode} setTextMode={(on) => setTabState({ filterTextMode: on })}
          text={ts.filterText} setText={(text) => setTabState({ filterText: text })}
          historyKey={filterHistory} onApply={handleApplyFilter}
          onClear={() => {
            setTabState({ filters: [], filterText: null, showFilter: false })
            setTabFilters([])
            if (!tableName) return
            useEditorStore.getState().setSql(tableQuery(driver, tableName))
            void executeQuery(true)
          }} />
      )}

      {/* Sort panel */}
      {showSort && (
        <SortPanel columns={columns} sorts={sorts}
          setSorts={(s) => setTabState({ sorts: s })} onApply={handleApplySort}
          onClear={() => {
            setTabState({ sorts: [], showSort: false })
            void sortByMulti([])
          }} />
      )}

      {/* Table */}
      {orderedColumns.length > 0 && (
        <div className="flex-1 min-h-0 overflow-auto select-none">
          <div style={{ minWidth: totalWidth }}>
            <DndContext sensors={sensors} collisionDetection={closestCenter} onDragEnd={handleDragEnd}>
              <SortableContext items={orderedColumns.map((c) => c.name)} strategy={horizontalListSortingStrategy}>
                <div className="sticky top-0 z-10 flex border-b border-border-strong bg-surface-raised" style={{ height: 32 }}>
                  <div
                    className={cn('flex-shrink-0 flex items-center justify-center border-r border-border-subtle bg-surface-raised', isTableMode ? 'w-9' : 'w-12')}
                    style={pinnedCols.length > 0 ? { position: 'sticky', left: 0, zIndex: 12 } : undefined}>
                    {isTableMode ? <Checkbox checked={allSelected} onCheckedChange={toggleAll} className="h-3.5 w-3.5" /> : <span className="text-[10px] text-text-muted font-mono">#</span>}
                  </div>
                  {orderedColumns.map((col) => (
                    <SortableColumnHeader key={col.name} col={col} width={getColWidth(col.name)} sortBy={sortBy ?? null}
                      sortMulti={result?.sortMulti ?? []}
                      onSort={(e) => sortByColumn(col.name, e.shiftKey)} onResize={(delta) => handleResize(col.name, delta)}
                      isPinned={pinnedCols.includes(col.name)}
                      hiddenCount={hiddenCols.length}
                      {...(pinnedLeftOffsets[col.name] !== undefined ? { stickyLeft: pinnedLeftOffsets[col.name] } : {})}
                      onAddFilter={() => setTabState({ filters: [...getTabState().filters, { column: col.name, operator: '=', value: '' }], filterText: null, filterTextMode: false, showFilter: true, showSort: false })}
                      onPin={() => togglePin(col.name)}
                      onHide={() => hideCol(col.name)}
                      onFitWidth={() => fitColWidth(col.name)}
                      onShowHidden={() => setTabState({ hiddenCols: [] })} />
                  ))}
                </div>
              </SortableContext>
            </DndContext>
            {rows.map((row, i) => {
              const rowContent = (
                <div
                  className={cn('flex border-b border-border-subtle hover:bg-surface-raised/60 transition-colors', i % 2 === 1 && 'bg-surface/30', selected.has(i) && 'bg-primary/5 hover:bg-primary/10')}
                  style={{ height: 30 }}>
                  <div
                    className={cn('flex-shrink-0 flex items-center justify-center border-r border-border-subtle', isTableMode ? 'w-9' : 'w-12', pinnedCols.length > 0 && 'bg-card')}
                    style={pinnedCols.length > 0 ? { position: 'sticky', left: 0, zIndex: 3 } : undefined}>
                    {isTableMode ? <Checkbox checked={selected.has(i)} onCheckedChange={() => toggleRow(i)} className="h-3.5 w-3.5" />
                      : <span className="text-[10px] text-text-muted font-mono tabular-nums">{page * pageSize + i + 1}</span>}
                  </div>
                  {orderedColumns.map((col) => {
                    const val = row?.[col.name]
                    const isEditing = isTableMode && editingCell?.rowIdx === i && editingCell?.colName === col.name
                    const isCellSelected = selectedCells.has(cellKey(i, col.name))
                    return (
                      <div key={col.name}
                        data-cell-key={cellKey(i, col.name)}
                        className={cn(
                          'flex items-center px-3 border flex-shrink-0 overflow-hidden transition-colors',
                          isEditing ? 'border-primary p-0' :
                          isCellSelected ? 'border-primary/50 bg-primary/5' :
                          'border-transparent hover:border-primary/30',
                          pinnedLeftOffsets[col.name] !== undefined && !isCellSelected && !isEditing && 'bg-card',
                        )}
                        style={{ width: getColWidth(col.name), ...(pinnedLeftOffsets[col.name] !== undefined ? { position: 'sticky', left: pinnedLeftOffsets[col.name], zIndex: 2 } : {}) }}
                        onMouseDown={(e) => handleCellMouseDown(i, col.name, e)}
                        onMouseEnter={() => handleCellMouseEnter(i, col.name)}
                        onMouseUp={() => { isDraggingRef.current = false }}
                        onDoubleClick={() => startEditing(i, col.name)}
                        onContextMenu={() => setCtxCell({ row, colName: col.name })}>
                        {isEditing ? (
                          <input
                            autoFocus
                            value={editValue}
                            onChange={(e) => setEditValue(e.target.value)}
                            onKeyDown={(e) => {
                              if (e.key === 'Enter') { e.preventDefault(); void commitEdit() }
                              if (e.key === 'Escape') cancelEdit()
                              if (e.key === 'Tab') { e.preventDefault(); void commitEdit() }
                            }}
                            onBlur={() => void commitEdit()}
                            className="w-full h-full text-[12px] font-mono bg-background px-3 py-1 outline-none border-none"
                          />
                        ) : (
                          <span className="text-[12px] font-mono truncate">
                            {val === null ? <span className="text-text-muted italic">NULL</span>
                              : val === undefined ? <span className="text-text-muted/40">—</span>
                              : typeof val === 'object' ? <span className="text-muted-foreground">{JSON.stringify(val)}</span>
                              : <span className="text-foreground">{String(val)}</span>}
                          </span>
                        )}
                      </div>
                    )
                  })}
                </div>
              )

              if (!isTableMode) return (
                <ContextMenu key={page * pageSize + i}>
                  <ContextMenuTrigger asChild>{rowContent}</ContextMenuTrigger>
                  {(() => {
                    const ctxColName = ctxCell?.row === row ? ctxCell.colName : ''
                    const isMultiCellSel = selectedCells.size > 1 && selectedCells.has(cellKey(i, ctxColName))
                    const cellSelRowIdxs = isMultiCellSel
                      ? [...new Set(Array.from(selectedCells).map((k) => parseInt(k.split(':')[0]!, 10)))].sort((a, b) => a - b)
                      : []
                    const cellSelRows = cellSelRowIdxs.map((r) => rows[r]).filter(Boolean) as Record<string, unknown>[]
                    const colNames = orderedColumns.map((c) => c.name)
                    const selCols = isMultiCellSel ? colNames.filter((cn) => cellSelRowIdxs.some((r) => selectedCells.has(cellKey(r, cn)))) : []

                    const copyCell = () => {
                      if (isMultiCellSel) {
                        const text = cellSelRowIdxs.map((r) => selCols.map((cn) => {
                          if (!selectedCells.has(cellKey(r, cn))) return ''
                          const v = rows[r]?.[cn]; return v === null ? 'NULL' : v === undefined ? '' : String(v)
                        }).join('\t')).join('\n')
                        copyText(text)
                      } else {
                        const val = ctxCell?.row === row ? row[ctxCell.colName] : undefined
                        const text = val === null ? 'NULL' : val === undefined ? '' : typeof val === 'object' ? JSON.stringify(val) : String(val)
                        copyText(text)
                      }
                    }
                    const copyRow = () => {
                      const rowsToCopy = isMultiCellSel ? cellSelRows : [row]
                      const text = rowsToCopy.map((r) => orderedColumns.map((c) => { const v = r[c.name]; return v === null ? 'NULL' : v === undefined ? '' : String(v) }).join('\t')).join('\n')
                      copyText(text)
                    }
                    return (
                      <ContextMenuContent className="w-52">
                        <ContextMenuItem className="gap-2 text-xs" onClick={copyCell}>
                          <ClipboardCopy className="h-3.5 w-3.5" />
                          {isMultiCellSel ? t('ctx.copyCells', { rows: String(cellSelRowIdxs.length), cols: String(selCols.length) }) : t('ctx.copyCell')}
                        </ContextMenuItem>
                        <ContextMenuItem className="gap-2 text-xs" onClick={copyRow}>
                          <Copy className="h-3.5 w-3.5" />
                          {isMultiCellSel ? t('ctx.copyRows', { count: String(cellSelRows.length) }) : t('ctx.copyRow')}
                        </ContextMenuItem>
                        {ctxCell?.row === row && (<>
                          <ContextMenuSeparator />
                          <ContextMenuItem disabled={isMultiCellSel} className="gap-2 text-xs" onClick={() => togglePin(ctxCell.colName)}>
                            {pinnedCols.includes(ctxCell.colName) ? <PinOff className="h-3.5 w-3.5" /> : <Pin className="h-3.5 w-3.5" />}
                            {pinnedCols.includes(ctxCell.colName) ? t('col.unpin') : t('col.pin')}
                          </ContextMenuItem>
                          <ContextMenuItem disabled={isMultiCellSel} className="gap-2 text-xs" onClick={() => fitColWidth(ctxCell.colName)}>
                            <ArrowLeftRight className="h-3.5 w-3.5" />{t('col.fitWidth')}
                          </ContextMenuItem>
                          <ContextMenuItem disabled={isMultiCellSel} className="gap-2 text-xs" onClick={() => hideCol(ctxCell.colName)}>
                            <EyeOff className="h-3.5 w-3.5" />{t('col.hide')}
                          </ContextMenuItem>
                          {hiddenCols.length > 0 && (
                            <ContextMenuItem className="gap-2 text-xs" onClick={() => setTabState({ hiddenCols: [] })}>
                              <Eye className="h-3.5 w-3.5" />{t('col.showHidden', { count: String(hiddenCols.length) })}
                            </ContextMenuItem>
                          )}
                        </>)}
                      </ContextMenuContent>
                    )
                  })()}
                </ContextMenu>
              )

              return (
                <ContextMenu key={page * pageSize + i}>
                  <ContextMenuTrigger asChild>{rowContent}</ContextMenuTrigger>
                  {(() => {
                    const isMultiRowSel = selected.has(i) && selected.size > 1
                    const ctxColName = ctxCell?.row === row ? ctxCell.colName : ''
                    const isMultiCellSel = selectedCells.size > 1 && selectedCells.has(cellKey(i, ctxColName))
                    const isMulti = isMultiRowSel || isMultiCellSel

                    // Rows implied by cell selection
                    const cellSelRowIdxs = isMultiCellSel
                      ? [...new Set(Array.from(selectedCells).map((k) => parseInt(k.split(':')[0]!, 10)))].sort((a, b) => a - b)
                      : []
                    const cellSelRows = cellSelRowIdxs.map((r) => rows[r]).filter(Boolean) as Record<string, unknown>[]
                    const colNames = orderedColumns.map((c) => c.name)
                    const selCols = isMultiCellSel ? colNames.filter((cn) => cellSelRowIdxs.some((r) => selectedCells.has(cellKey(r, cn)))) : []

                    const copyCell = () => {
                      if (isMultiCellSel) {
                        const text = cellSelRowIdxs.map((r) => selCols.map((cn) => {
                          if (!selectedCells.has(cellKey(r, cn))) return ''
                          const v = rows[r]?.[cn]
                          return v === null ? 'NULL' : v === undefined ? '' : String(v)
                        }).join('\t')).join('\n')
                        copyText(text)
                      } else {
                        const val = ctxCell?.row === row ? row[ctxCell.colName] : undefined
                        const text = val === null ? 'NULL' : val === undefined ? '' : typeof val === 'object' ? JSON.stringify(val) : String(val)
                        copyText(text)
                      }
                    }

                    const copyRows = () => {
                      const rowsToCopy = isMultiRowSel ? selectedRows : isMultiCellSel ? cellSelRows : [row]
                      const text = rowsToCopy.map((r) => orderedColumns.map((c) => { const v = r[c.name]; return v === null ? 'NULL' : v === undefined ? '' : String(v) }).join('\t')).join('\n')
                      copyText(text)
                    }

                    const deleteRows = () => {
                      if (isMultiRowSel) {
                        setDeleteMultiConfirm({ count: selected.size, action: handleDeleteSelected })
                        return
                      }
                      if (isMultiCellSel) {
                        setDeleteMultiConfirm({
                          count: cellSelRows.length,
                          action: async () => {
                            if (!activeConnectionId) return
                            if (!keys) { toast.error(t('table.noPrimaryKey')); return }
                            if (await runStatement(activeConnectionId, deleteRowsStatement(driver, tableName, keys, cellSelRows))) return
                            await reloadTab()
                            setTabState({ selected: new Set() })
                          },
                        })
                        return
                      }
                      setDeleteConfirmRow(row)
                    }

                    const deleteLabel = isMultiRowSel
                      ? t('ctx.deleteRecords', { count: String(selected.size) })
                      : isMultiCellSel
                        ? t('ctx.deleteRecords', { count: String(cellSelRows.length) })
                        : t('ctx.deleteRecord')

                    return (
                      <ContextMenuContent className="w-52">
                        <ContextMenuItem className="gap-2 text-xs" onClick={copyCell}>
                          <ClipboardCopy className="h-3.5 w-3.5" />
                          {isMultiCellSel ? t('ctx.copyCells', { rows: String(cellSelRowIdxs.length), cols: String(selCols.length) }) : t('ctx.copyCell')}
                        </ContextMenuItem>
                        <ContextMenuItem className="gap-2 text-xs" onClick={copyRows}>
                          <Copy className="h-3.5 w-3.5" />
                          {isMultiRowSel ? t('ctx.copyRows', { count: String(selected.size) }) : isMultiCellSel ? t('ctx.copyRows', { count: String(cellSelRows.length) }) : t('ctx.copyRow')}
                        </ContextMenuItem>
                        {ctxCell?.row === row && (<>
                          <ContextMenuSeparator />
                          <ContextMenuItem disabled={isMulti} className="gap-2 text-xs" onClick={() => {
                            const colName = ctxCell.colName
                            const val = row[colName]
                            const op = val === null ? 'IS NULL' : '='
                            const filterValue = val === null ? '' : typeof val === 'object' ? JSON.stringify(val) : String(val)
                            const ts = getTabState()
                            setTabState({ filters: [...ts.filters, { column: colName, operator: op, value: filterValue }], filterText: null, showFilter: true, showSort: false })
                          }}>
                            <Filter className="h-3.5 w-3.5" />
                            {t('ctx.addAsFilter')}
                          </ContextMenuItem>
                        </>)}
                        <ContextMenuSeparator />
                        <ContextMenuItem disabled={isMulti} className="gap-2 text-xs" onClick={() => setSheetState({ mode: 'edit', editRow: row })}>
                          <Pencil className="h-3.5 w-3.5" />
                          {t('ctx.editRecord')}
                        </ContextMenuItem>
                        <ContextMenuSeparator />
                        <ContextMenuItem className="gap-2 text-xs text-destructive focus:text-destructive" onClick={deleteRows}>
                          <Trash2 className="h-3.5 w-3.5" />
                          {deleteLabel}
                        </ContextMenuItem>
                      </ContextMenuContent>
                    )
                  })()}
                </ContextMenu>
              )
            })}
          </div>
        </div>
      )}

      {(rows.length > 0 || page > 0) && (
        <PaginationBar page={page} totalPages={totalPages} pageSize={pageSize} totalRows={total}
          onPage={goToPage} onPageSize={setResultPageSize} onRefresh={reloadTab} onExport={handleExport} />
      )}

      {/* Record sheet (insert / edit) */}
      {isTableMode && sheetState && (
        <RecordSheet open mode={sheetState.mode} {...(sheetState.editRow ? { editRow: sheetState.editRow } : {})}
          onClose={() => setSheetState(null)} columns={columns} driver={driver} keys={keys} />
      )}

      {/* Delete confirmation dialog */}
      <Dialog open={deleteConfirmRow !== null} onOpenChange={(o) => { if (!o) setDeleteConfirmRow(null) }}>
        <DialogContent className="sm:max-w-sm bg-card border-border-subtle">
          <DialogHeader><DialogTitle className="text-base">{t('ctx.deleteRecordTitle')}</DialogTitle></DialogHeader>
          <p className="text-sm text-muted-foreground">
            {t('ctx.deleteRecordConfirm')}
          </p>
          <SlideToConfirm
            label={t('admin.slideToDelete')}
            onConfirm={async () => {
              if (!deleteConfirmRow || !tableName || !activeConnectionId) return
              if (!keys) { toast.error(t('table.noPrimaryKey')); return }
              if (await runStatement(activeConnectionId, deleteRowsStatement(driver, tableName, keys, [deleteConfirmRow]))) return
              await reloadTab()
              setDeleteConfirmRow(null)
            }}
          />
        </DialogContent>
      </Dialog>

      {/* Multi-row delete confirmation dialog */}
      <Dialog open={deleteMultiConfirm !== null} onOpenChange={(o) => { if (!o) setDeleteMultiConfirm(null) }}>
        <DialogContent className="sm:max-w-sm bg-card border-border-subtle">
          <DialogHeader><DialogTitle className="text-base">{t('ctx.deleteRecordTitle')}</DialogTitle></DialogHeader>
          <p className="text-sm text-muted-foreground">
            {t('ctx.deleteRecordsConfirm', { count: String(deleteMultiConfirm?.count ?? 0) })}
          </p>
          <SlideToConfirm
            label={t('ctx.slideToDelete', { count: String(deleteMultiConfirm?.count ?? 0) })}
            onConfirm={async () => {
              if (!deleteMultiConfirm) return
              await deleteMultiConfirm.action()
              setDeleteMultiConfirm(null)
            }}
          />
        </DialogContent>
      </Dialog>
    </div>
  )
}

const GHOST_WIDTHS = [18, 26, 14, 22, 30, 16]

/** A query on its way: a ghost grid under a card with the elapsed time. */
function RunningState({ label }: { label: string }) {
  const [elapsed, setElapsed] = useState(0)
  useEffect(() => {
    const start = performance.now()
    const id = window.setInterval(() => setElapsed(performance.now() - start), 100)
    return () => window.clearInterval(id)
  }, [])
  const seconds = elapsed / 1000
  const time = seconds < 60 ? `${seconds.toFixed(1)} s` : `${Math.floor(seconds / 60)} min ${String(Math.floor(seconds % 60)).padStart(2, '0')} s`

  return (
    <div className="relative flex flex-1 flex-col overflow-hidden" role="status" aria-live="polite">
      <div className="relative h-0.5 w-full overflow-hidden bg-primary/10">
        <div className="run-progress absolute inset-y-0 left-0 w-1/4 rounded-full bg-gradient-to-r from-transparent via-primary to-transparent" />
      </div>
      <div aria-hidden className="pointer-events-none absolute inset-x-0 top-0.5 bottom-0 overflow-hidden [mask-image:linear-gradient(to_bottom,black_10%,transparent_90%)]">
        <div className="flex h-8 items-center gap-6 border-b border-border-subtle bg-surface/40 px-4">
          {GHOST_WIDTHS.map((w, i) => <div key={i} className="h-2 rounded-full bg-text-muted/30" style={{ width: `${w * 4}px` }} />)}
        </div>
        {Array.from({ length: 14 }, (_, row) => (
          <div key={row} className="flex h-7 items-center gap-6 border-b border-border-subtle/50 px-4">
            {GHOST_WIDTHS.map((w, i) => (
              <div
                key={i}
                className="run-ghost h-1.5 rounded-full bg-text-muted/20"
                style={{ width: `${(w - 4 + ((row * 7 + i * 5) % 9)) * 4}px`, animationDelay: `${(row * 80 + i * 40) % 1600}ms` }}
              />
            ))}
          </div>
        ))}
      </div>
      <div className="relative m-auto flex items-center gap-3 rounded-xl border border-border-subtle bg-card/90 px-5 py-3 shadow-xl shadow-black/30 backdrop-blur-sm">
        <span className="relative flex h-8 w-8 items-center justify-center">
          <span className="absolute inset-0 rounded-full border-2 border-primary/15" />
          <span className="absolute inset-0 animate-spin rounded-full border-2 border-transparent border-t-primary" />
          <span className="h-2 w-2 animate-pulse rounded-full bg-primary shadow-[0_0_12px] shadow-primary" />
        </span>
        <span className="flex flex-col">
          <span className="text-sm font-medium text-foreground">{label}</span>
          <span className="font-mono text-[11px] tabular-nums text-text-muted">{time}</span>
        </span>
      </div>
    </div>
  )
}
