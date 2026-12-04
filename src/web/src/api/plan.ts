import { api } from './client'

export type PlanWarning =
  | { kind: 'fullScan'; rows: number | null }
  | { kind: 'misestimate'; estimated: number; actual: number; factor: number }
  | { kind: 'diskSort' }
  | { kind: 'manyLoops'; loops: number }
  | { kind: 'noJoinPredicate' }
  | { kind: 'missingStats' }

export type PlanNode = {
  id: number
  operation: string
  relation: string | null
  index: string | null
  details: string[]
  estimatedRows: number | null
  actualRows: number | null
  loops: number | null
  startupCost: number | null
  /** Cost including the children. */
  totalCost: number | null
  /** Cost of the node alone. */
  selfCost: number | null
  /** selfCost / sum of all selfCost (0..1). */
  costShare: number | null
  /** Inclusive time, all loops (ANALYZE). */
  actualTimeMs: number | null
  selfTimeMs: number | null
  timeShare: number | null
  warnings: PlanWarning[]
  props: Record<string, unknown>
  children: PlanNode[]
}

export type Plan = {
  format: string
  analyzed: boolean
  root: PlanNode
  totalCost: number | null
  totalTimeMs: number | null
  planningTimeMs: number | null
  executionTimeMs: number | null
  nodeCount: number
  raw: string
  rawFormat: 'json' | 'text' | 'xml'
}

export type ExplainRequest = {
  connectionId: string
  database?: string | undefined
  sql: string
  analyze?: boolean
  force?: boolean
}

export const planApi = {
  explain: (body: ExplainRequest) => api.post<Plan>('/query/explain', body),
}
