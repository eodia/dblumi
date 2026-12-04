import { useCallback, useEffect, useRef, useState, type ClipboardEvent, type DragEvent, type KeyboardEvent } from 'react'
import { useVirtualizer } from '@tanstack/react-virtual'
import { ArrowLeft, ArrowRight, ChevronDown, Columns3, Download, FileUp, Pencil, Plus, Rows3, Trash2 } from 'lucide-react'
import { toast } from 'sonner'
import {
  datasetLimitError, mergeTables, moveColumn, normalizeRows, parseClipboard, pasteBlock, readDatasetFile, toCsv, uniqueColumnNames,
  type DatasetTable,
} from '@/lib/api-client/datasets'
import { Button } from '@/components/ui/button'
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuSeparator, DropdownMenuTrigger } from '@/components/ui/dropdown-menu'
import { Tip } from '@/components/ui/tooltip'
import { useI18n } from '@/i18n'
import { cn } from '@/lib/utils'
import { errorMessage } from './common'
import { ChoiceDialog, downloadText, fileSafe } from './datasets-ui'

const ROW_H = 28
const COL_W = 160
const GUTTER = 48
const ACCEPT = '.csv,.tsv,.txt,.json,.xlsx,.xls'

type Cell = { r: number; c: number }

/** Adds a column named `colN` (unique) at `at`. */
function insertColumn(table: DatasetTable, at: number): DatasetTable {
  const columns = [...table.columns]
  columns.splice(at, 0, '')
  const named = uniqueColumnNames(columns.map((c, i) => (i === at ? `col${table.columns.length + 1}` : c)))
  return { columns: named, rows: normalizeRows(table.columns.length, table.rows).map((r) => { const x = [...r]; x.splice(at, 0, ''); return x }) }
}

/**
 * An editable grid of strings (a dataset): virtualised rows, keyboard navigation (arrows, Tab, Enter, F2, Delete),
 * paste of a spreadsheet block, drag & drop / import of a CSV, JSON or Excel file, CSV export.
 */
export function DatasetGrid({ table, onChange, name, readOnly = false, toolbarEnd }: {
  table: DatasetTable
  onChange: (table: DatasetTable) => void
  /** Used for the exported file name. */
  name: string
  readOnly?: boolean
  toolbarEnd?: React.ReactNode
}) {
  const { t } = useI18n()
  const { columns, rows } = table
  const scrollRef = useRef<HTMLDivElement>(null)
  const fileRef = useRef<HTMLInputElement>(null)
  const [sel, setSel] = useState<Cell | null>(null)
  const [edit, setEditState] = useState<(Cell & { value: string }) | null>(null)
  const editRef = useRef<(Cell & { value: string }) | null>(null)
  const setEdit = (e: (Cell & { value: string }) | null) => { editRef.current = e; setEditState(e) }
  const [renaming, setRenaming] = useState<{ c: number; value: string } | null>(null)
  const cancelRename = useRef(false)
  const [dragCol, setDragCol] = useState<number | null>(null)
  const [dropActive, setDropActive] = useState(false)
  const [pending, setPending] = useState<{ file: string; table: DatasetTable } | null>(null)

  const virt = useVirtualizer({
    count: rows.length,
    getScrollElement: () => scrollRef.current,
    estimateSize: () => ROW_H,
    overscan: 12,
    scrollMargin: ROW_H,
    scrollPaddingStart: ROW_H,
  })

  // Keeps the selection inside the table when rows or columns go away.
  useEffect(() => {
    if (sel && (sel.r >= rows.length || sel.c >= columns.length)) setSel(rows.length && columns.length ? { r: Math.min(sel.r, rows.length - 1), c: Math.min(sel.c, columns.length - 1) } : null)
  }, [rows.length, columns.length, sel])

  const focusGrid = () => scrollRef.current?.focus({ preventScroll: true })

  const reveal = useCallback((cell: Cell) => {
    virt.scrollToIndex(cell.r, { align: 'auto' })
    const el = scrollRef.current
    if (!el) return
    const left = GUTTER + cell.c * COL_W
    if (left - GUTTER < el.scrollLeft) el.scrollLeft = left - GUTTER
    else if (left + COL_W > el.scrollLeft + el.clientWidth) el.scrollLeft = left + COL_W - el.clientWidth
  }, [virt])

  const select = (cell: Cell) => { setSel(cell); reveal(cell) }

  const setCell = (r: number, c: number, value: string) => {
    if ((rows[r]?.[c] ?? '') === value) return
    onChange({ columns, rows: rows.map((row, i) => (i === r ? columns.map((_, j) => (j === c ? value : row[j] ?? '')) : row)) })
  }

  const addRow = (at = rows.length) => {
    const next = [...rows]
    next.splice(at, 0, columns.map(() => ''))
    onChange({ columns, rows: next })
    return at
  }

  const addColumn = (at = columns.length) => {
    const next = insertColumn(table, at)
    onChange(next.rows.length ? next : { ...next, rows: [next.columns.map(() => '')] })
    setSel({ r: Math.min(sel?.r ?? 0, Math.max(rows.length, 1) - 1), c: at })
  }

  const removeRow = (r: number) => onChange({ columns, rows: rows.filter((_, i) => i !== r) })
  const removeColumn = (c: number) => onChange({ columns: columns.filter((_, i) => i !== c), rows: rows.map((row) => row.filter((_, i) => i !== c)) })

  const renameColumn = (c: number, value: string) => {
    const v = value.trim()
    if (!v || v === columns[c]) return
    if (columns.some((x, i) => i !== c && x === v)) { toast.error(t('api.ds.duplicateColumn', { name: v })); return }
    onChange({ columns: columns.map((x, i) => (i === c ? v : x)), rows })
  }

  const commit = (move?: 'down' | 'right' | 'left') => {
    const cur = editRef.current
    if (!cur) return
    editRef.current = null
    const { r, c, value } = cur
    setEdit(null)
    let next = rows
    if ((rows[r]?.[c] ?? '') !== value) next = rows.map((row, i) => (i === r ? columns.map((_, j) => (j === c ? value : row[j] ?? '')) : row))
    if (move === 'down' && r + 1 >= rows.length) next = [...next, columns.map(() => '')]
    if (next !== rows) onChange({ columns, rows: next })
    if (move === 'down') select({ r: r + 1, c })
    else if (move === 'right' || move === 'left') select(step({ r, c }, move === 'right' ? 1 : -1))
    if (move) focusGrid()
  }

  /** The next / previous cell in reading order (Tab). */
  const step = (cell: Cell, dir: 1 | -1): Cell => {
    let { r, c } = cell
    c += dir
    if (c >= columns.length) { c = 0; r = Math.min(r + 1, rows.length - 1) }
    if (c < 0) { c = columns.length - 1; r = Math.max(r - 1, 0) }
    return { r, c }
  }

  const startEdit = (cell: Cell, value?: string) => {
    if (readOnly) return
    setSel(cell)
    setEdit({ ...cell, value: value ?? rows[cell.r]?.[cell.c] ?? '' })
  }

  const onGridKey = (e: KeyboardEvent<HTMLDivElement>) => {
    if (edit || renaming || e.target !== e.currentTarget) return
    if (!rows.length || !columns.length) return
    const cur = sel ?? { r: 0, c: 0 }
    const go = (cell: Cell) => { e.preventDefault(); select({ r: Math.max(0, Math.min(rows.length - 1, cell.r)), c: Math.max(0, Math.min(columns.length - 1, cell.c)) }) }
    const ctrl = e.ctrlKey || e.metaKey
    switch (e.key) {
      case 'ArrowUp': return go({ r: ctrl ? 0 : cur.r - 1, c: cur.c })
      case 'ArrowDown': return go({ r: ctrl ? rows.length - 1 : cur.r + 1, c: cur.c })
      case 'ArrowLeft': return go({ r: cur.r, c: ctrl ? 0 : cur.c - 1 })
      case 'ArrowRight': return go({ r: cur.r, c: ctrl ? columns.length - 1 : cur.c + 1 })
      case 'Home': return go({ r: ctrl ? 0 : cur.r, c: 0 })
      case 'End': return go({ r: ctrl ? rows.length - 1 : cur.r, c: columns.length - 1 })
      case 'PageDown': return go({ r: cur.r + 20, c: cur.c })
      case 'PageUp': return go({ r: cur.r - 20, c: cur.c })
      case 'Tab': return go(step(cur, e.shiftKey ? -1 : 1))
      case 'Enter': case 'F2': e.preventDefault(); return startEdit(cur)
      case 'Delete': case 'Backspace':
        if (!readOnly) { e.preventDefault(); setCell(cur.r, cur.c, '') }
        return
    }
    if (ctrl && e.key.toLowerCase() === 'c') {
      e.preventDefault()
      void navigator.clipboard?.writeText(rows[cur.r]?.[cur.c] ?? '')
      return
    }
    if (!ctrl && !e.altKey && e.key.length === 1) {
      e.preventDefault()
      startEdit(cur, e.key)
    }
  }

  const onPaste = (e: ClipboardEvent<HTMLDivElement>) => {
    if (readOnly || renaming) return
    const text = e.clipboardData.getData('text/plain')
    if (edit && !/[\t\n]/.test(text.replace(/(\r?\n)+$/, ''))) return
    const block = parseClipboard(text)
    if (!block.length) return
    e.preventDefault()
    const at = edit ? { row: edit.r, col: edit.c } : { row: sel?.r ?? 0, col: sel?.c ?? 0 }
    setEdit(null)
    onChange(pasteBlock(table, columns.length ? at : { row: 0, col: 0 }, block))
    focusGrid()
  }

  const loadFile = async (file: File) => {
    try {
      const parsed = await readDatasetFile(file)
      if (!parsed.columns.length) { toast.error(t('api.ds.importEmpty')); return }
      if (!rows.length) onChange(mergeTables(table, parsed, 'replace'))
      else setPending({ file: file.name, table: parsed })
    } catch (e) {
      toast.error(t('api.ds.importError', { error: errorMessage(e) }))
    }
  }

  const onDrop = (e: DragEvent<HTMLDivElement>) => {
    setDropActive(false)
    if (readOnly || !e.dataTransfer.types.includes('Files')) return
    e.preventDefault()
    const file = e.dataTransfer.files[0]
    if (file) void loadFile(file)
  }

  const limit = datasetLimitError(table)
  const width = GUTTER + columns.length * COL_W + (readOnly ? 0 : 40)
  const items = virt.getVirtualItems()

  return (
    <div className="flex min-h-0 flex-1 flex-col gap-2">
      <div className="flex flex-wrap items-center gap-1.5 text-xs">
        {!readOnly && (
          <>
            <Button variant="outline" size="sm" className="h-7 gap-1.5 text-xs" onClick={() => addColumn()}><Columns3 className="h-3.5 w-3.5" />{t('api.ds.addColumn')}</Button>
            <Button variant="outline" size="sm" className="h-7 gap-1.5 text-xs" disabled={!columns.length} onClick={() => { const r = addRow(); select({ r, c: sel?.c ?? 0 }); focusGrid() }}><Rows3 className="h-3.5 w-3.5" />{t('api.ds.addRow')}</Button>
            <Button variant="outline" size="sm" className="h-7 gap-1.5 text-xs" onClick={() => fileRef.current?.click()}><FileUp className="h-3.5 w-3.5" />{t('api.ds.import')}</Button>
          </>
        )}
        <Button variant="outline" size="sm" className="h-7 gap-1.5 text-xs" disabled={!columns.length} onClick={() => downloadText(`${fileSafe(name)}.csv`, toCsv(table), 'text/csv;charset=utf-8')}>
          <Download className="h-3.5 w-3.5" />{t('api.ds.exportCsv')}
        </Button>
        <input ref={fileRef} type="file" accept={ACCEPT} className="hidden" onChange={(e) => { const f = e.target.files?.[0]; e.target.value = ''; if (f) void loadFile(f) }} />
        <span className="ml-auto text-text-muted">{t('api.ds.size', { rows: rows.length, cols: columns.length })}</span>
        {toolbarEnd}
      </div>
      {limit && <p className="text-xs text-destructive">{limit}</p>}
      <div
        ref={scrollRef}
        tabIndex={0}
        role="grid"
        aria-rowcount={rows.length}
        aria-colcount={columns.length}
        className={cn('relative min-h-0 flex-1 overflow-auto rounded-md border border-border text-xs outline-none focus-visible:ring-1 focus-visible:ring-primary/50', dropActive && 'ring-2 ring-primary')}
        onKeyDown={onGridKey}
        onPaste={onPaste}
        onDragOver={(e) => { if (!readOnly && e.dataTransfer.types.includes('Files')) { e.preventDefault(); setDropActive(true) } }}
        onDragLeave={(e) => { if (e.currentTarget === e.target) setDropActive(false) }}
        onDrop={onDrop}
      >
        <div className="sticky top-0 z-20 flex bg-card" style={{ width, height: ROW_H }}>
          <div className="sticky left-0 z-10 shrink-0 border-b border-r border-border bg-card" style={{ width: GUTTER }} />
          {columns.map((col, c) => (
            <div
              key={`${c}:${col}`}
              role="columnheader"
              draggable={!readOnly && !renaming}
              onDragStart={(e) => { setDragCol(c); e.dataTransfer.effectAllowed = 'move'; e.dataTransfer.setData('text/x-dataset-column', String(c)) }}
              onDragEnd={() => setDragCol(null)}
              onDragOver={(e) => { if (dragCol !== null) e.preventDefault() }}
              onDrop={(e) => { if (dragCol !== null) { e.preventDefault(); e.stopPropagation(); onChange(moveColumn(table, dragCol, c)); setDragCol(null) } }}
              onDoubleClick={() => { if (!readOnly) setRenaming({ c, value: col }) }}
              className={cn(
                'group flex shrink-0 items-center gap-1 border-b border-r border-border px-2 font-medium',
                sel?.c === c && 'bg-primary/10',
                dragCol === c && 'opacity-50',
                !readOnly && 'cursor-grab',
              )}
              style={{ width: COL_W }}
            >
              {renaming?.c === c ? (
                <input
                  autoFocus
                  data-grid-editing=""
                  className="h-6 w-full rounded border border-primary bg-background px-1 font-mono text-xs outline-none"
                  value={renaming.value}
                  onChange={(e) => setRenaming({ c, value: e.target.value })}
                  onFocus={(e) => e.currentTarget.select()}
                  onBlur={() => { if (!cancelRename.current) renameColumn(c, renaming.value); cancelRename.current = false; setRenaming(null) }}
                  onKeyDown={(e) => {
                    if (e.key === 'Enter') { e.preventDefault(); renameColumn(c, renaming.value); cancelRename.current = true; setRenaming(null); focusGrid() }
                    if (e.key === 'Escape') { e.preventDefault(); cancelRename.current = true; setRenaming(null); focusGrid() }
                  }}
                />
              ) : (
                <>
                  <span className="flex-1 truncate font-mono">{col}</span>
                  {!readOnly && (
                    <DropdownMenu>
                      <DropdownMenuTrigger asChild>
                        <button aria-label={t('api.ds.columnMenu')} className="rounded p-0.5 text-text-muted opacity-0 hover:text-foreground group-hover:opacity-100 data-[state=open]:opacity-100">
                          <ChevronDown className="h-3 w-3" />
                        </button>
                      </DropdownMenuTrigger>
                      <DropdownMenuContent align="start" className="w-48">
                        <DropdownMenuItem className="gap-2 text-xs" onClick={() => setRenaming({ c, value: col })}><Pencil className="h-3.5 w-3.5" />{t('api.rename')}</DropdownMenuItem>
                        <DropdownMenuItem className="gap-2 text-xs" onClick={() => addColumn(c)}><Plus className="h-3.5 w-3.5" />{t('api.ds.insertLeft')}</DropdownMenuItem>
                        <DropdownMenuItem className="gap-2 text-xs" onClick={() => addColumn(c + 1)}><Plus className="h-3.5 w-3.5" />{t('api.ds.insertRight')}</DropdownMenuItem>
                        <DropdownMenuItem className="gap-2 text-xs" disabled={c === 0} onClick={() => onChange(moveColumn(table, c, c - 1))}><ArrowLeft className="h-3.5 w-3.5" />{t('api.ds.moveLeft')}</DropdownMenuItem>
                        <DropdownMenuItem className="gap-2 text-xs" disabled={c === columns.length - 1} onClick={() => onChange(moveColumn(table, c, c + 1))}><ArrowRight className="h-3.5 w-3.5" />{t('api.ds.moveRight')}</DropdownMenuItem>
                        <DropdownMenuSeparator />
                        <DropdownMenuItem className="gap-2 text-xs text-destructive focus:text-destructive" onClick={() => removeColumn(c)}><Trash2 className="h-3.5 w-3.5" />{t('api.ds.deleteColumn')}</DropdownMenuItem>
                      </DropdownMenuContent>
                    </DropdownMenu>
                  )}
                </>
              )}
            </div>
          ))}
          {!readOnly && (
            <Tip label={t('api.ds.addColumn')}>
              <button aria-label={t('api.ds.addColumn')} className="flex w-10 shrink-0 items-center justify-center border-b border-border text-text-muted hover:text-foreground" onClick={() => addColumn()}>
                <Plus className="h-3.5 w-3.5" />
              </button>
            </Tip>
          )}
        </div>
        <div className="relative" style={{ width, height: virt.getTotalSize() }}>
          {items.map((item) => {
            const r = item.index
            const row = rows[r]!
            return (
              <div key={item.key} role="row" className="group/row absolute left-0 flex" style={{ top: 0, height: ROW_H, transform: `translateY(${item.start - ROW_H}px)` }}>
                <div className={cn('sticky left-0 z-10 flex shrink-0 items-center justify-end gap-1 border-b border-r border-border bg-card px-1.5 text-[10px] text-text-muted', sel?.r === r && 'bg-primary/10 text-foreground')} style={{ width: GUTTER }}>
                  {!readOnly && (
                    <Tip label={t('api.ds.deleteRow')}>
                      <button aria-label={t('api.ds.deleteRow')} className="hidden hover:text-destructive group-hover/row:block" onClick={() => removeRow(r)}><Trash2 className="h-3 w-3" /></button>
                    </Tip>
                  )}
                  <span className="group-hover/row:hidden">{r + 1}</span>
                </div>
                {columns.map((_, c) => {
                  const selected = sel?.r === r && sel.c === c
                  if (edit && edit.r === r && edit.c === c) {
                    return (
                      <input
                        key={c}
                        autoFocus
                        data-grid-editing=""
                        className="shrink-0 border-b border-r border-primary bg-background px-2 font-mono text-xs outline-none ring-1 ring-inset ring-primary"
                        style={{ width: COL_W, height: ROW_H }}
                        value={edit.value}
                        onChange={(e) => setEdit({ ...edit, value: e.target.value })}
                        onBlur={() => commit()}
                        onKeyDown={(e) => {
                          if (e.key === 'Enter') { e.preventDefault(); commit('down') }
                          else if (e.key === 'Tab') { e.preventDefault(); commit(e.shiftKey ? 'left' : 'right') }
                          else if (e.key === 'Escape') { e.preventDefault(); e.stopPropagation(); setEdit(null); focusGrid() }
                        }}
                      />
                    )
                  }
                  return (
                    <div
                      key={c}
                      role="gridcell"
                      aria-selected={selected}
                      className={cn('shrink-0 truncate border-b border-r border-border px-2 font-mono leading-7', selected && 'ring-1 ring-inset ring-primary bg-primary/5')}
                      style={{ width: COL_W }}
                      onMouseDown={() => { setSel({ r, c }); setTimeout(focusGrid) }}
                      onDoubleClick={() => startEdit({ r, c })}
                    >
                      {row[c] ?? ''}
                    </div>
                  )
                })}
              </div>
            )
          })}
        </div>
        {!columns.length && (
          <div className="pointer-events-none absolute inset-0 flex items-center justify-center p-6 text-center text-xs text-text-muted">
            {readOnly ? t('api.ds.emptyReadOnly') : t('api.ds.emptyGrid')}
          </div>
        )}
        {dropActive && (
          <div className="pointer-events-none absolute inset-0 z-30 flex items-center justify-center bg-primary/5 text-sm font-medium text-primary">{t('api.ds.dropHere')}</div>
        )}
      </div>
      {pending && (
        <ChoiceDialog
          title={t('api.ds.importTitle', { name: pending.file })}
          message={t('api.ds.importMessage', { rows: pending.table.rows.length, cols: pending.table.columns.length })}
          onClose={() => setPending(null)}
          choices={[
            { label: t('api.ds.append'), variant: 'outline', onSelect: () => onChange(mergeTables(table, pending.table, 'append')) },
            { label: t('api.ds.replace'), variant: 'destructive', onSelect: () => onChange(mergeTables(table, pending.table, 'replace')) },
          ]}
        />
      )}
    </div>
  )
}
