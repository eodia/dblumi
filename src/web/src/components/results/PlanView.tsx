import { Fragment, useEffect, useMemo, useRef, useState } from 'react'
import {
  AlertCircle, AlertTriangle, ChevronDown, ChevronRight, Code2, Copy, Flame, ListTree, Loader2, RotateCw, ScanSearch, X,
} from 'lucide-react'
import { useI18n, type TranslationKey } from '@/i18n'
import type { Plan, PlanNode, PlanWarning } from '@/api/plan'
import { Button } from '@/components/ui/button'
import { AnalyzeConfirmDialog } from '@/components/results/ExplainButton'
import { usePlanStore, type PlanEntry } from '@/stores/plan.store'
import {
  flatten, formatCount, formatMs, heat, hotNodes, initialExpanded, nodeShare, planMetric, supportsAnalyze,
} from '@/lib/plan'
import type { DbDriver } from '@/api/connections'
import { cn, copyText } from '@/lib/utils'
import { Tip } from '@/components/ui/tooltip'

const BAR_COLORS = ['bg-text-muted/40', 'bg-success/70', 'bg-warning/70', 'bg-warning', 'bg-destructive'] as const
const TEXT_COLORS = ['text-text-muted', 'text-success', 'text-warning', 'text-warning', 'text-destructive'] as const

function warningLabel(t: (k: TranslationKey, r?: Record<string, string | number>) => string, w: PlanWarning): string {
  switch (w.kind) {
    case 'fullScan': return w.rows != null ? t('plan.warn.fullScanRows', { rows: formatCount(w.rows) }) : t('plan.warn.fullScan')
    case 'misestimate': return t('plan.warn.misestimate', { estimated: formatCount(w.estimated), actual: formatCount(w.actual), factor: formatCount(Math.round(w.factor)) })
    case 'diskSort': return t('plan.warn.diskSort')
    case 'manyLoops': return t('plan.warn.manyLoops', { loops: formatCount(w.loops) })
    case 'noJoinPredicate': return t('plan.warn.noJoinPredicate')
    case 'missingStats': return t('plan.warn.missingStats')
  }
}

function prettyRaw(plan: Plan): string {
  if (plan.rawFormat !== 'json') return plan.raw
  try { return JSON.stringify(JSON.parse(plan.raw), null, 2) } catch { return plan.raw }
}

function propValue(value: unknown): string {
  if (value == null) return '—'
  if (typeof value === 'object') return JSON.stringify(value)
  return String(value)
}

export function PlanView({ tabId, entry, driver }: { tabId: string; entry: PlanEntry; driver: DbDriver | undefined }) {
  const { t } = useI18n()
  const close = usePlanStore((s) => s.close)
  const explainActive = usePlanStore((s) => s.explainActive)
  const [confirm, setConfirm] = useState(false)
  const [raw, setRaw] = useState(false)
  const { plan } = entry

  const header = (
    <div className="flex items-center gap-2 h-8 px-3 border-b border-border-subtle bg-surface flex-shrink-0">
      <ScanSearch className="h-3.5 w-3.5 text-primary flex-shrink-0" />
      <span className="text-xs font-medium">{t('plan.title')}</span>
      {entry.analyze && <span className="text-[10px] px-1.5 rounded bg-warning/15 text-warning font-medium">ANALYZE</span>}
      {plan && <PlanTotals plan={plan} />}
      <div className="ml-auto flex items-center gap-1">
        {plan && (<>
          <Button variant={raw ? 'ghost' : 'default'} size="sm" className="h-6 text-xs gap-1" onClick={() => setRaw(false)} aria-pressed={!raw}>
            <ListTree className="h-3 w-3" />{t('plan.tree')}
          </Button>
          <Button variant={raw ? 'default' : 'ghost'} size="sm" className="h-6 text-xs gap-1" onClick={() => setRaw(true)} aria-pressed={raw}>
            <Code2 className="h-3 w-3" />{t('plan.raw')}
          </Button>
          <Tip label={t('plan.copyRaw')}><Button variant="ghost" size="sm" className="h-6 w-6 p-0" aria-label={t('plan.copyRaw')}
            onClick={() => void copyText(prettyRaw(plan))}>
            <Copy className="h-3 w-3" />
          </Button></Tip>
          <div className="w-px h-4 bg-border-subtle mx-1" />
        </>)}
        {entry.status !== 'running' && (
          <Button variant="ghost" size="sm" className="h-6 text-xs gap-1" onClick={() => void explainActive({ sql: entry.sql, analyze: entry.analyze })}>
            <RotateCw className="h-3 w-3" />{t('plan.refresh')}
          </Button>
        )}
        {supportsAnalyze(driver) && !entry.analyze && entry.status !== 'running' && (
          <Button variant="ghost" size="sm" className="h-6 text-xs gap-1" onClick={() => setConfirm(true)}>
            <AlertTriangle className="h-3 w-3 text-warning" />{t('plan.explainAnalyze')}
          </Button>
        )}
        <Tip label={t('plan.close')}><Button variant="ghost" size="sm" className="h-6 w-6 p-0" aria-label={t('plan.close')} onClick={() => close(tabId)}>
          <X className="h-3.5 w-3.5" />
        </Button></Tip>
      </div>
      <AnalyzeConfirmDialog open={confirm} onOpenChange={setConfirm} onConfirm={() => void explainActive({ sql: entry.sql, analyze: true })} />
    </div>
  )

  return (
    <div className="flex flex-col h-full bg-background overflow-hidden">
      {header}
      {entry.status === 'running' && (
        <div className="flex flex-1 items-center justify-center gap-2 text-xs text-text-muted">
          <Loader2 className="h-4 w-4 animate-spin" />{entry.analyze ? t('plan.runningAnalyze') : t('plan.running')}
        </div>
      )}
      {entry.status === 'error' && (
        <div className="flex flex-1 items-center justify-center gap-2 px-6">
          <AlertCircle className="h-4 w-4 text-destructive flex-shrink-0" />
          <span className="text-xs text-destructive whitespace-pre-wrap">{entry.error ?? t('results.error')}</span>
        </div>
      )}
      {entry.status === 'done' && plan && (raw
        ? <pre className="flex-1 overflow-auto p-3 text-[11px] leading-relaxed font-mono text-foreground/90 select-text">{prettyRaw(plan)}</pre>
        : <PlanTree plan={plan} />)}
    </div>
  )
}

function PlanTotals({ plan }: { plan: Plan }) {
  const { t } = useI18n()
  const parts: string[] = []
  if (plan.totalCost != null) parts.push(`${t('plan.cost')} ${formatCount(plan.totalCost)}`)
  if (plan.planningTimeMs != null) parts.push(`${t('plan.planning')} ${formatMs(plan.planningTimeMs)}`)
  if (plan.executionTimeMs != null) parts.push(`${t('plan.execution')} ${formatMs(plan.executionTimeMs)}`)
  else if (plan.totalTimeMs != null) parts.push(`${t('plan.time')} ${formatMs(plan.totalTimeMs)}`)
  parts.push(t('plan.nodes', { count: plan.nodeCount }))
  return <span className="text-[11px] text-text-muted tabular-nums truncate">{parts.join(' · ')}</span>
}

function PlanTree({ plan }: { plan: Plan }) {
  const { t } = useI18n()
  const metric = planMetric(plan)
  const hot = useMemo(() => hotNodes(plan), [plan])
  const [expanded, setExpanded] = useState(() => initialExpanded(plan))
  const [selectedId, setSelectedId] = useState<number>(() => [...hot][0] ?? plan.root.id)
  const [hoverId, setHoverId] = useState<number | null>(null)
  const treeRef = useRef<HTMLDivElement>(null)

  useEffect(() => {
    setExpanded(initialExpanded(plan))
    setSelectedId([...hotNodes(plan)][0] ?? plan.root.id)
  }, [plan])

  const byId = useMemo(() => new Map(flatten(plan.root).map((n) => [n.id, n])), [plan])
  const parentOf = useMemo(() => {
    const map = new Map<number, number>()
    for (const n of byId.values()) for (const c of n.children) map.set(c.id, n.id)
    return map
  }, [byId])

  // Visible rows, in display order, with their depth.
  const visible = useMemo(() => {
    const out: { node: PlanNode; depth: number }[] = []
    const walk = (node: PlanNode, depth: number) => {
      out.push({ node, depth })
      if (expanded.has(node.id)) node.children.forEach((c) => walk(c, depth + 1))
    }
    walk(plan.root, 0)
    return out
  }, [plan, expanded])

  const toggle = (id: number, open?: boolean) => setExpanded((cur) => {
    const next = new Set(cur)
    if (open ?? !next.has(id)) next.add(id)
    else next.delete(id)
    return next
  })

  const onKeyDown = (e: React.KeyboardEvent) => {
    const index = visible.findIndex((v) => v.node.id === selectedId)
    const node = byId.get(selectedId)
    if (!node) return
    const move = (i: number) => {
      const target = visible[Math.max(0, Math.min(visible.length - 1, i))]
      if (target) {
        setSelectedId(target.node.id)
        treeRef.current?.querySelector(`[data-node="${target.node.id}"]`)?.scrollIntoView({ block: 'nearest' })
      }
    }
    if (e.key === 'ArrowDown') move(index + 1)
    else if (e.key === 'ArrowUp') move(index - 1)
    else if (e.key === 'Home') move(0)
    else if (e.key === 'End') move(visible.length - 1)
    else if (e.key === 'ArrowRight') {
      if (node.children.length && !expanded.has(node.id)) toggle(node.id, true)
      else if (node.children.length) move(index + 1)
    } else if (e.key === 'ArrowLeft') {
      if (expanded.has(node.id) && node.children.length) toggle(node.id, false)
      else { const parent = parentOf.get(node.id); if (parent != null) move(visible.findIndex((v) => v.node.id === parent)) }
    } else if (e.key === 'Enter' || e.key === ' ') toggle(node.id)
    else return
    e.preventDefault()
  }

  const detailNode = byId.get(hoverId ?? selectedId) ?? plan.root
  const metricLabel = metric === 'time' ? t('plan.time') : t('plan.cost')
  const columns = ['minmax(200px,1fr)', '72px', ...(plan.analyzed ? ['72px', '56px'] : []), ...(metric ? ['80px', '140px'] : [])].join(' ')

  return (
    <div className="flex flex-1 min-h-0">
      <div className="flex flex-col flex-1 min-w-0">
        <div ref={treeRef} role="tree" aria-label={t('plan.title')} tabIndex={0} onKeyDown={onKeyDown}
          className="flex-1 overflow-auto outline-none focus-visible:ring-1 focus-visible:ring-ring/50"
          onMouseLeave={() => setHoverId(null)}>
          <div style={{ gridTemplateColumns: columns }} className="sticky top-0 z-10 w-max min-w-full grid gap-2 px-3 h-6 items-center border-b border-border-subtle bg-surface text-[10px] uppercase tracking-wide text-text-muted">
            <span>{t('plan.operation')}</span>
            <span className="text-right">{t('plan.estRows')}</span>
            {plan.analyzed && <span className="text-right">{t('plan.actualRows')}</span>}
            {plan.analyzed && <span className="text-right">{t('plan.loops')}</span>}
            {metric && <span className="text-right">{metric === 'time' ? t('plan.selfTime') : t('plan.totalCost')}</span>}
            {metric && <span>{t('plan.share', { metric: metricLabel })}</span>}
          </div>
          {visible.map(({ node, depth }) => {
            const share = nodeShare(node, metric)
            const level = heat(share)
            const isHot = hot.has(node.id)
            const open = expanded.has(node.id)
            return (
              <div key={node.id} data-node={node.id} role="treeitem" aria-level={depth + 1} aria-selected={node.id === selectedId}
                aria-expanded={node.children.length ? open : undefined}
                onClick={() => setSelectedId(node.id)}
                onMouseEnter={() => setHoverId(node.id)}
                style={{ gridTemplateColumns: columns }}
                className={cn(
                  'w-max min-w-full grid gap-2 px-3 h-7 items-center text-xs cursor-default border-l-2',
                  node.id === selectedId ? 'bg-primary/10 border-l-primary' : isHot ? 'bg-destructive/5 border-l-destructive' : 'border-l-transparent hover:bg-surface-raised',
                )}>
                <div className="flex items-center min-w-0 gap-1" style={{ paddingLeft: depth * 16 }}>
                  {node.children.length ? (
                    <button type="button" tabIndex={-1} className="h-4 w-4 flex items-center justify-center text-text-muted hover:text-foreground flex-shrink-0"
                      onClick={(e) => { e.stopPropagation(); toggle(node.id) }} aria-label={open ? t('plan.collapse') : t('plan.expand')}>
                      {open ? <ChevronDown className="h-3 w-3" /> : <ChevronRight className="h-3 w-3" />}
                    </button>
                  ) : <span className="w-4 flex-shrink-0" />}
                  {isHot && <Flame className="h-3 w-3 text-destructive flex-shrink-0" aria-label={t('plan.hot')} />}
                  <span className={cn('font-medium truncate', isHot && 'text-destructive')}>{node.operation}</span>
                  {node.relation && <span className="font-mono text-[11px] text-primary truncate">{node.relation}</span>}
                  {node.index && <span className="text-[11px] text-text-muted truncate">{t('plan.usingIndex', { index: node.index })}</span>}
                  {node.warnings.length > 0 && (
                    <Tip label={node.warnings.map((w) => warningLabel(t, w)).join('\n')}><span className="flex items-center gap-0.5 text-warning flex-shrink-0">
                      <AlertTriangle className="h-3 w-3" />
                      {node.warnings.length > 1 && <span className="text-[10px]">{node.warnings.length}</span>}
                    </span></Tip>
                  )}
                </div>
                <span className="text-right tabular-nums text-text-muted">{formatCount(node.estimatedRows)}</span>
                {plan.analyzed && (
                  <span className={cn('text-right tabular-nums', node.warnings.some((w) => w.kind === 'misestimate') ? 'text-warning' : 'text-foreground/90')}>
                    {formatCount(node.actualRows)}
                  </span>
                )}
                {plan.analyzed && <span className="text-right tabular-nums text-text-muted">{formatCount(node.loops)}</span>}
                {metric && (
                  <span className="text-right tabular-nums">
                    {metric === 'time' ? formatMs(node.selfTimeMs) : formatCount(node.totalCost)}
                  </span>
                )}
                {metric ? (
                  <Tip label={`${(share * 100).toFixed(1)} %`}><div className="flex items-center gap-1.5">
                    <div className="flex-1 h-1.5 rounded-full bg-border-subtle overflow-hidden">
                      <div className={cn('h-full rounded-full', BAR_COLORS[level])} style={{ width: `${Math.max(share * 100, share > 0 ? 2 : 0)}%` }} />
                    </div>
                    <span className={cn('w-10 text-right text-[11px] tabular-nums', TEXT_COLORS[level])}>{Math.round(share * 100)} %</span>
                  </div></Tip>
                ) : null}
              </div>
            )
          })}
        </div>
      </div>
      <NodeDetails node={detailNode} analyzed={plan.analyzed} />
    </div>
  )
}

function NodeDetails({ node, analyzed }: { node: PlanNode; analyzed: boolean }) {
  const { t } = useI18n()
  const rows: [string, string][] = [
    [t('plan.estRows'), formatCount(node.estimatedRows)],
    ...(analyzed ? [[t('plan.actualRows'), formatCount(node.actualRows)], [t('plan.loops'), formatCount(node.loops)]] as [string, string][] : []),
    ...(node.startupCost != null ? [[t('plan.startupCost'), formatCount(node.startupCost)]] as [string, string][] : []),
    ...(node.totalCost != null ? [[t('plan.totalCost'), formatCount(node.totalCost)], [t('plan.selfCost'), formatCount(node.selfCost)]] as [string, string][] : []),
    ...(node.actualTimeMs != null ? [[t('plan.totalTime'), formatMs(node.actualTimeMs)], [t('plan.selfTime'), formatMs(node.selfTimeMs)]] as [string, string][] : []),
  ]
  const props = Object.entries(node.props)
  return (
    <aside className="w-56 lg:w-72 flex-shrink-0 border-l border-border-subtle bg-surface overflow-auto text-xs" aria-live="polite">
      <div className="px-3 py-2 border-b border-border-subtle">
        <div className="font-medium break-words">{node.operation}</div>
        {node.relation && <div className="font-mono text-[11px] text-primary break-all">{node.relation}</div>}
        {node.index && <div className="text-[11px] text-text-muted break-all">{t('plan.usingIndex', { index: node.index })}</div>}
      </div>
      {node.warnings.length > 0 && (
        <ul className="px-3 py-2 space-y-1 border-b border-border-subtle">
          {node.warnings.map((w, i) => (
            <li key={i} className="flex gap-1.5 text-warning"><AlertTriangle className="h-3 w-3 mt-0.5 flex-shrink-0" />{warningLabel(t, w)}</li>
          ))}
        </ul>
      )}
      <dl className="px-3 py-2 grid grid-cols-[auto_1fr] gap-x-3 gap-y-0.5 border-b border-border-subtle">
        {rows.map(([k, v]) => (<Fragment key={k}><dt className="text-text-muted">{k}</dt><dd className="text-right tabular-nums">{v}</dd></Fragment>))}
      </dl>
      {node.details.length > 0 && (
        <ul className="px-3 py-2 space-y-1 border-b border-border-subtle font-mono text-[11px] text-foreground/90">
          {node.details.map((d, i) => <li key={i} className="break-words">{d}</li>)}
        </ul>
      )}
      {props.length > 0 && (
        <div className="px-3 py-2">
          <div className="text-[10px] uppercase tracking-wide text-text-muted mb-1">{t('plan.properties')}</div>
          <dl className="grid grid-cols-[auto_1fr] gap-x-3 gap-y-0.5">
            {props.map(([k, v]) => (<Fragment key={k}><dt className="text-text-muted break-all">{k}</dt><dd className="font-mono text-[11px] break-all select-text">{propValue(v)}</dd></Fragment>))}
          </dl>
        </div>
      )}
    </aside>
  )
}
