// src/web/src/components/overview/TableNode.tsx
import { memo } from 'react'
import { Handle, Position, type NodeProps } from '@xyflow/react'
import { Table2, Eye, Plus, Trash2, Pencil, X } from 'lucide-react'
import { isViewType, type SchemaTable } from '@/api/connections'
import { useI18n } from '@/i18n'
import { COL_H } from './erd-layout'
import { Tip } from '@/components/ui/tooltip'

export const COL_LIMIT = 10

type Column = SchemaTable['columns'][number]

export type TableNodeData = {
  table: SchemaTable
  visibleColCount: number
  isExpanded: boolean
  /** Edit mode: column handles to draw relations, add/edit/drop buttons. */
  editable: boolean
  onToggleExpand: (name: string) => void
  onClickTable: (name: string) => void
  onAddColumn?: (table: SchemaTable) => void
  onEditColumn?: (table: SchemaTable, column: Column) => void
  onDropColumn?: (table: SchemaTable, column: Column) => void
  onDropTable?: (table: SchemaTable) => void
}

/** Column handle ids: `cl:` / `cr:` + column, left and right side (connection mode is loose, any end can start a link). */
export const columnHandle = (side: 'l' | 'r', column: string) => `c${side}:${column}`
export const handleColumn = (handle: string | null | undefined): string | null =>
  handle && /^c[lr]:/.test(handle) ? handle.slice(3) : null

const hidden = '!opacity-0 !w-1 !h-1 !min-w-0 !min-h-0 !border-0 !pointer-events-none'
const colHandle = '!w-2.5 !h-2.5 !border-2 !border-card !bg-primary/70 hover:!bg-primary !z-10'

const iconBtn = 'nodrag nopan inline-flex h-5 w-5 items-center justify-center rounded text-muted-foreground hover:bg-surface-overlay hover:text-foreground'

export const TableNode = memo(function TableNode({ data }: NodeProps) {
  const { t } = useI18n()
  const { table, visibleColCount, isExpanded, editable, onToggleExpand, onClickTable, onAddColumn, onEditColumn, onDropColumn, onDropTable } = data as TableNodeData
  const hasMore = table.columns.length > COL_LIMIT
  const isView = isViewType(table.type)
  const canEdit = editable && !isView

  return (
    <div className="relative rounded border border-border bg-card shadow-sm text-foreground">
      <Handle id="t-in" type="target" position={Position.Left} className={hidden} isConnectable={false} />
      <Handle id="t-out" type="source" position={Position.Right} className={hidden} isConnectable={false} />

      {/* Header */}
      <div
        className="group/header flex items-center gap-1.5 px-2.5 border-b border-border bg-surface-raised rounded-t cursor-pointer hover:bg-surface-overlay transition-colors h-9"
        onClick={() => onClickTable(table.name)}
      >
        {isView
          ? <Eye className="h-3 w-3 text-violet-400 flex-shrink-0" />
          : <Table2 className="h-3 w-3 text-blue-400 flex-shrink-0" />}
        <span className="text-[11px] font-semibold truncate">{table.name}</span>
        {canEdit ? (
          <span className="ml-auto flex items-center gap-0.5">
            <Tip label={t('erd.addColumn')}><button type="button" className={iconBtn} aria-label={t('erd.addColumn')} onClick={(e) => { e.stopPropagation(); onAddColumn?.(table) }}>
              <Plus className="h-3 w-3" />
            </button></Tip>
            <Tip label={t('erd.dropTable')}><button type="button" className={`${iconBtn} hover:!text-destructive`} aria-label={t('erd.dropTable')} onClick={(e) => { e.stopPropagation(); onDropTable?.(table) }}>
              <Trash2 className="h-3 w-3" />
            </button></Tip>
          </span>
        ) : (
          <span className="ml-auto text-[9px] text-muted-foreground/50">{table.columns.length}</span>
        )}
      </div>

      {/* Columns */}
      {table.columns.slice(0, visibleColCount).map((col) => (
        <div
          key={col.name}
          className="group/col relative flex items-center gap-1.5 px-2.5 border-b border-border/20 last:border-0"
          style={{ height: COL_H }}
        >
          {canEdit && (
            <>
              <Handle id={columnHandle('l', col.name)} type="source" position={Position.Left} className={colHandle} />
              <Handle id={columnHandle('r', col.name)} type="source" position={Position.Right} className={colHandle} />
            </>
          )}
          {col.primaryKey && (
            <span className="text-[9px] font-bold text-amber-400 flex-shrink-0 leading-none">PK</span>
          )}
          {table.foreignKeys?.some((fk) => fk.fields.includes(col.name)) && (
            <span className="text-[9px] font-bold text-blue-400 flex-shrink-0 leading-none">FK</span>
          )}
          <span className="text-[10px] truncate flex-1">{col.name}</span>
          {canEdit && (
            <span className="hidden group-hover/col:flex items-center gap-0.5">
              <Tip label={t('erd.editColumnShort')}><button type="button" className={iconBtn} aria-label={t('erd.editColumnShort')} onClick={(e) => { e.stopPropagation(); onEditColumn?.(table, col) }}>
                <Pencil className="h-2.5 w-2.5" />
              </button></Tip>
              <Tip label={t('erd.dropColumn')}><button type="button" className={`${iconBtn} hover:!text-destructive`} aria-label={t('erd.dropColumn')} onClick={(e) => { e.stopPropagation(); onDropColumn?.(table, col) }}>
                <X className="h-3 w-3" />
              </button></Tip>
            </span>
          )}
          <span className={`text-[9px] text-muted-foreground/60 flex-shrink-0 truncate max-w-[70px] ${canEdit ? 'group-hover/col:hidden' : ''}`}>{col.dataType}</span>
        </div>
      ))}

      {/* Expand/collapse */}
      {hasMore && (
        <button
          type="button"
          className="nodrag flex items-center justify-center w-full text-[9px] text-muted-foreground hover:text-foreground transition-colors border-t border-border/20"
          style={{ height: COL_H }}
          onClick={(e) => { e.stopPropagation(); onToggleExpand(table.name) }}
        >
          {isExpanded ? t('erd.showLess') : t('erd.moreColumns', { count: table.columns.length - COL_LIMIT })}
        </button>
      )}
    </div>
  )
})
