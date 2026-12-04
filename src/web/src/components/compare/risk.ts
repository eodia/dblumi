import type { CompareRisk, CompareStatement } from '@/api/compare'

export type RiskLevel = CompareRisk['level']

const RANK: Record<RiskLevel, number> = { info: 1, warning: 2, danger: 3 }

/** `schema.name`: the `object` the server gives the statements of an object. */
export const objectKey = (schema: string, name: string) => (schema ? `${schema}.${name}` : name)

/** The most severe risk level of the statements (commented ones included), `null` when none carries one. */
export function maxRisk(statements: CompareStatement[]): RiskLevel | null {
  let max: RiskLevel | null = null
  for (const s of statements) {
    const level = s.risk?.level
    if (level && (!max || RANK[level] > RANK[max])) max = level
  }
  return max
}

/** Statement count and most severe risk by `object`. */
export function risksByObject(statements: CompareStatement[]): Map<string, { count: number; risk: RiskLevel | null }> {
  const out = new Map<string, { count: number; risk: RiskLevel | null }>()
  for (const s of statements) {
    if (!s.object) continue
    const cur = out.get(s.object) ?? { count: 0, risk: null }
    cur.count++
    const level = s.risk?.level
    if (level && (!cur.risk || RANK[level] > RANK[cur.risk])) cur.risk = level
    out.set(s.object, cur)
  }
  return out
}

/**
 * The statements of the selected objects (`null`: all of them), in order.
 * Statements of no object (SQLite `PRAGMA foreign_keys`) are kept when
 * another statement is. The schema comparison is exact only when the server
 * filters (`objects` option): it also moves the views and keys that depend
 * on a selected table; this is the client-side preview / data comparison filter.
 */
export function statementsForObjects(statements: CompareStatement[], objects: string[] | null | undefined, targetSchema: string): CompareStatement[] {
  if (!objects) return statements
  const wanted = new Set<string>()
  for (const o of objects) {
    wanted.add(o)
    wanted.add(objectKey(targetSchema, o))
  }
  const kept = statements.filter((s) => s.object && wanted.has(s.object))
  if (kept.length === 0) return []
  return statements.filter((s) => !s.object || wanted.has(s.object))
}
