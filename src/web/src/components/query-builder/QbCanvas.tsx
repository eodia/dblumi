import { memo } from 'react'
import {
  BaseEdge,
  EdgeLabelRenderer,
  Handle,
  Position,
  getBezierPath,
  type EdgeProps,
  type NodeProps,
} from '@xyflow/react'
import { Table2, Eye, X } from 'lucide-react'
import { isViewType, type SchemaTable } from '@/api/connections'
import { useI18n } from '@/i18n'
import { columnHandle } from '@/components/overview/TableNode'
import {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuRadioGroup,
  DropdownMenuRadioItem,
  DropdownMenuTrigger,
} from '@/components/ui/dropdown-menu'
import { JoinGlyph } from './JoinGlyph'
import type { JoinType, QbJoin, QbTable } from './sql-builder'
import { Tip } from '@/components/ui/tooltip'

export type QbNodeData = {
  qb: QbTable
  schema: SchemaTable | undefined
  /** Columns ticked in the output (`*` for all). */
  selected: Set<string>
  onToggleColumn: (tableId: string, column: string) => void
  onAlias: (tableId: string, alias: string) => void
  onRemove: (tableId: string) => void
}

const colHandle = '!w-2 !h-2 !min-w-0 !min-h-0 !border-2 !border-card !bg-primary/60 hover:!bg-primary'

export const QbTableNode = memo(function QbTableNode({ data }: NodeProps) {
  const { t } = useI18n()
  const { qb, schema, selected, onToggleColumn, onAlias, onRemove } = data as QbNodeData
  const columns = schema?.columns ?? []

  return (
    <div className="w-[230px] rounded-md border border-border bg-card text-foreground shadow-sm">
      <div className="flex items-center gap-1.5 rounded-t-md border-b border-border bg-surface-raised px-2 py-1.5">
        {isViewType(schema?.type)
          ? <Eye className="h-3 w-3 flex-shrink-0 text-violet-400" />
          : <Table2 className="h-3 w-3 flex-shrink-0 text-blue-400" />}
        <Tip label={qb.table}><span className="min-w-0 flex-1 truncate text-[11px] font-semibold">{qb.table}</span></Tip>
        <input
          value={qb.alias}
          onChange={(e) => onAlias(qb.id, e.target.value)}
          placeholder={t('qb.alias')}
          aria-label={t('qb.alias')}
          className="nodrag h-5 w-16 rounded border border-border-subtle bg-surface px-1 font-mono text-[10px] focus:outline-none focus:ring-1 focus:ring-ring"
        />
        <Tip label={t('qb.removeTable')}><button
          type="button"
          className="nodrag inline-flex h-5 w-5 items-center justify-center rounded text-muted-foreground hover:bg-surface-overlay hover:text-destructive"
          onClick={() => onRemove(qb.id)}
          aria-label={t('qb.removeTable')}
        >
          <X className="h-3 w-3" />
        </button></Tip>
      </div>
      <label className="nodrag flex h-6 cursor-pointer items-center gap-2 border-b border-border/30 px-2.5 text-[10px] italic text-muted-foreground hover:bg-surface-overlay/50">
        <input type="checkbox" className="h-3 w-3 accent-primary" checked={selected.has('*')} onChange={() => onToggleColumn(qb.id, '*')} />
        {t('qb.allColumns')}
      </label>
      {columns.map((c) => (
        <div key={c.name} className="relative flex h-6 items-center border-b border-border/20 last:border-0 last:rounded-b-md hover:bg-surface-overlay/50">
          <Handle id={columnHandle('l', c.name)} type="source" position={Position.Left} className={colHandle} />
          <Handle id={columnHandle('r', c.name)} type="source" position={Position.Right} className={colHandle} />
          <label className="nodrag flex h-full min-w-0 flex-1 cursor-pointer items-center gap-2 px-2.5">
            <input type="checkbox" className="h-3 w-3 accent-primary" checked={selected.has(c.name)} onChange={() => onToggleColumn(qb.id, c.name)} />
            {c.primaryKey && <span className="text-[9px] font-bold leading-none text-amber-400">PK</span>}
            <span className="min-w-0 flex-1 truncate text-[10px]">{c.name}</span>
            <span className="max-w-[70px] flex-shrink-0 truncate text-[9px] text-muted-foreground/60">{c.dataType}</span>
          </label>
        </div>
      ))}
    </div>
  )
})

export type QbEdgeData = {
  join: QbJoin
  types: JoinType[]
  onType: (id: string, type: JoinType) => void
  onRemove: (id: string) => void
}

export function QbJoinEdge({ id, sourceX, sourceY, targetX, targetY, sourcePosition, targetPosition, data, markerEnd }: EdgeProps) {
  const { t } = useI18n()
  const { join, types, onType, onRemove } = data as QbEdgeData
  const [path, labelX, labelY] = getBezierPath({ sourceX, sourceY, targetX, targetY, sourcePosition, targetPosition })
  return (
    <>
      <BaseEdge id={id} path={path} {...(markerEnd ? { markerEnd } : {})} style={{ stroke: 'var(--color-primary)', strokeWidth: 1.5, opacity: 0.7 }} />
      <EdgeLabelRenderer>
        <div
          className="nodrag nopan absolute flex items-center gap-0.5 rounded border border-border bg-card px-0.5 shadow-sm"
          style={{ transform: `translate(-50%, -50%) translate(${labelX}px, ${labelY}px)`, pointerEvents: 'all' }}
        >
          <DropdownMenu>
            <DropdownMenuTrigger asChild>
              <Tip label={`${join.leftColumn} = ${join.rightColumn}`}><button
                type="button"
                aria-label={t('qb.joinType')}
                className="inline-flex h-5 items-center gap-1 rounded px-1 text-[9px] font-semibold text-foreground hover:bg-surface-overlay focus:outline-none"
              >
                <JoinGlyph type={join.type} className="h-3 w-[20px] text-primary" />
                {join.type}
              </button></Tip>
            </DropdownMenuTrigger>
            <DropdownMenuContent align="center" className="min-w-[8rem]">
              <DropdownMenuRadioGroup value={join.type} onValueChange={(v) => onType(join.id, v as JoinType)}>
                {types.map((ty) => (
                  <DropdownMenuRadioItem key={ty} value={ty} className="gap-2 text-xs">
                    <JoinGlyph type={ty} className="h-5 w-8 text-primary" />
                    {ty}
                  </DropdownMenuRadioItem>
                ))}
              </DropdownMenuRadioGroup>
            </DropdownMenuContent>
          </DropdownMenu>
          <Tip label={t('qb.removeJoin')}><button
            type="button"
            onClick={() => onRemove(join.id)}
            aria-label={t('qb.removeJoin')}
            className="inline-flex h-4 w-4 items-center justify-center rounded text-muted-foreground hover:text-destructive"
          >
            <X className="h-2.5 w-2.5" />
          </button></Tip>
        </div>
      </EdgeLabelRenderer>
    </>
  )
}
