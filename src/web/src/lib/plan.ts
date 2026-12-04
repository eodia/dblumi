import type { DbDriver } from '@/api/connections'
import type { Plan, PlanNode } from '@/api/plan'
import { splitStatementsFor } from '@/lib/query-dialect'

/** Drivers whose plan the API turns into a tree (mirrors `supports` in engine/src/plan/route.rs). */
export const PLAN_DRIVERS: readonly DbDriver[] = ['postgresql', 'mysql', 'sqlite', 'mssql', 'oracle']
/** Drivers where EXPLAIN ANALYZE is offered (mirrors `supports_analyze`). */
export const PLAN_ANALYZE_DRIVERS: readonly DbDriver[] = ['postgresql', 'mysql']

export function supportsPlan(driver: DbDriver | undefined): boolean {
  return !!driver && PLAN_DRIVERS.includes(driver)
}

export function supportsAnalyze(driver: DbDriver | undefined): boolean {
  return !!driver && PLAN_ANALYZE_DRIVERS.includes(driver)
}

/** The statement to explain: the selection when there is one, else the first statement of the editor. */
export function explainTarget(driver: DbDriver | undefined, sql: string, selection = ''): string {
  const text = selection.trim() ? selection : sql
  return splitStatementsFor(driver, text)[0]?.trim() ?? ''
}

/** Pre-order list of every node. */
export function flatten(root: PlanNode): PlanNode[] {
  const out: PlanNode[] = []
  const walk = (node: PlanNode) => {
    out.push(node)
    node.children.forEach(walk)
  }
  walk(root)
  return out
}

/** Which metric drives the bars: measured time when the plan was analyzed, else the estimated cost. */
export function planMetric(plan: Plan): 'time' | 'cost' | null {
  if (plan.analyzed && plan.totalTimeMs != null) return 'time'
  if (plan.totalCost != null) return 'cost'
  return null
}

/** Share (0..1) of the plan spent in the node alone, for the chosen metric. */
export function nodeShare(node: PlanNode, metric: 'time' | 'cost' | null): number {
  if (metric === 'time') return node.timeShare ?? 0
  if (metric === 'cost') return node.costShare ?? 0
  return 0
}

/**
 * The nodes worth highlighting: the most expensive ones (at most `limit`)
 * among those weighing at least `minShare` of the plan.
 */
export function hotNodes(plan: Plan, limit = 3, minShare = 0.15): Set<number> {
  const metric = planMetric(plan)
  if (!metric) return new Set()
  const ranked = flatten(plan.root)
    .map((n) => ({ id: n.id, share: nodeShare(n, metric) }))
    .filter((n) => n.share >= minShare)
    .sort((a, b) => b.share - a.share)
    .slice(0, limit)
  return new Set(ranked.map((n) => n.id))
}

/** Heat level 0..4 of a share, for the bar / row colors. */
export function heat(share: number): 0 | 1 | 2 | 3 | 4 {
  if (share >= 0.5) return 4
  if (share >= 0.25) return 3
  if (share >= 0.1) return 2
  if (share >= 0.02) return 1
  return 0
}

/** Compact number: 1234567 → 1.2M, 12.345 → 12.35. */
export function formatCount(value: number | null | undefined): string {
  if (value == null || !Number.isFinite(value)) return '—'
  const abs = Math.abs(value)
  if (abs >= 1e9) return `${trim(value / 1e9)}G`
  if (abs >= 1e6) return `${trim(value / 1e6)}M`
  if (abs >= 1e4) return `${trim(value / 1e3)}k`
  return Number.isInteger(value) ? String(value) : trim(value)
}

export function formatMs(value: number | null | undefined): string {
  if (value == null || !Number.isFinite(value)) return '—'
  if (value >= 1000) return `${trim(value / 1000)} s`
  return `${trim(value)} ms`
}

function trim(value: number): string {
  return String(Number(value.toFixed(Math.abs(value) >= 100 ? 0 : Math.abs(value) >= 10 ? 1 : 2)))
}

/** Ids of the nodes to show expanded by default: everything up to `depth`, and the path to every hot node. */
export function initialExpanded(plan: Plan, depth = 6): Set<number> {
  const open = new Set<number>()
  const hot = hotNodes(plan)
  const walk = (node: PlanNode, level: number, path: number[]) => {
    if (level < depth) open.add(node.id)
    if (hot.has(node.id) || node.warnings.length > 0) path.forEach((id) => open.add(id))
    node.children.forEach((child) => walk(child, level + 1, [...path, node.id]))
  }
  walk(plan.root, 0, [])
  return open
}
