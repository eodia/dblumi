import { api } from './client'
import type { DbDriver } from './connections'

/** One side of a comparison: a connection, its database and, where it applies, a schema. */
export type CompareSide = { connectionId: string; database?: string | undefined; schema?: string | undefined }

export type CompareStatus = 'added' | 'removed' | 'modified' | 'identical'

export type CompareColumn = {
  name: string
  dataType: string
  nullable: boolean
  default: string | null
  autoIncrement: string | null
  /** Generated (computed) column: its expression, `stored` or virtual. */
  generated?: { expression: string; stored: boolean }
  comment?: string
  /** MySQL: `ON UPDATE` expression. */
  onUpdate?: string
  /** MySQL: collation when not the table's default. */
  collation?: string
}

export type ColumnDiff = {
  name: string
  status: CompareStatus
  changes: Array<'type' | 'nullable' | 'default' | 'autoIncrement' | 'generated' | 'comment' | 'collation'>
  source: CompareColumn | null
  target: CompareColumn | null
}

export type ItemDiff<T> = { name: string; status: CompareStatus; source: T | null; target: T | null }

export type CompareIndex = { name: string; columns: string[]; unique: boolean; constraint: boolean; method: string | null; predicate: string | null }
export type CompareForeignKey = {
  name: string
  columns: string[]
  refSchema: string | null
  refTable: string
  refColumns: string[]
  onDelete: string | null
  onUpdate: string | null
}
export type ComparePrimaryKey = { name: string | null; columns: string[] }
export type CompareCheck = { name: string; expression: string }
/** PostgreSQL enum type. */
export type CompareEnum = { name: string; values: string[] }
/** PostgreSQL sequence not owned by a column. */
export type CompareSequence = {
  name: string
  dataType: string | null
  start: number | null
  increment: number | null
  minValue: number | null
  maxValue: number | null
  cycle: boolean
}

export type TableDiff = {
  name: string
  status: CompareStatus
  columns: ColumnDiff[]
  primaryKey: ItemDiff<ComparePrimaryKey> | null
  indexes: ItemDiff<CompareIndex>[]
  foreignKeys: ItemDiff<CompareForeignKey>[]
  checks: ItemDiff<CompareCheck>[]
  /** Table comment change (name `COMMENT`). */
  comment: ItemDiff<string> | null
}

export type ViewDiff = { name: string; status: CompareStatus; materialized: boolean; source: string | null; target: string | null }

export type CompareSummary = { added: number; removed: number; modified: number; identical: number }

export type CompareRisk = { level: 'info' | 'warning' | 'danger'; message: string }

/** One statement of a generated script, in execution order (`commented`: emitted as a comment, not run). */
export type CompareStatement = {
  id: string
  sql: string
  kind: string
  object: string
  commented: boolean
  risk: CompareRisk | null
}

export type ApplyMode = 'transaction' | 'sequential' | 'dry_run'

export type ApplyStatementResult = { index: number; ok: boolean; durationMs: number; rowsAffected?: number; error?: string }

export type ApplyResult = {
  mode: ApplyMode
  transactional: boolean
  committed: boolean
  rolledBack: boolean
  results: ApplyStatementResult[]
  stoppedAt?: number
  durationMs: number
}

export type SchemaCompareResult = {
  driver: DbDriver
  sourceSchema: string
  targetSchema: string
  diff: {
    tables: TableDiff[]
    views: ViewDiff[]
    enums: ItemDiff<CompareEnum>[]
    sequences: ItemDiff<CompareSequence>[]
    summary: CompareSummary
  }
  script: string
  statements: CompareStatement[]
}

export type DataSample = {
  kind: 'onlyInSource' | 'onlyInTarget' | 'different'
  key: Record<string, unknown>
  columns: Array<{ name: string; source: unknown; target: unknown }>
}

export type TableDataResult = {
  name: string
  status: 'compared' | 'error'
  error?: string
  key: string[]
  columns: string[]
  sourceOnlyColumns: string[]
  targetOnlyColumns: string[]
  sourceRows: number
  targetRows: number
  identical: number
  onlyInSource: number
  onlyInTarget: number
  different: number
  columnDifferences: Array<{ name: string; count: number }>
  samples: DataSample[]
  truncated: boolean
}

export type DataCompareResult = {
  driver: DbDriver
  sourceSchema: string
  targetSchema: string
  maxRows: number
  tables: TableDataResult[]
  script: string
  statements: CompareStatement[]
}

export const compareApi = {
  schema: (source: CompareSide, target: CompareSide, options: { includeDrops?: boolean; includeViews?: boolean; objects?: string[] | undefined } = {}) =>
    api.post<SchemaCompareResult>('/compare/schema', { source, target, options }),
  data: (source: CompareSide, target: CompareSide, tables: string[], options: { maxRows?: number; sampleSize?: number } = {}) =>
    api.post<DataCompareResult>('/compare/data', { source, target, tables, options }),
  /** Runs statements on the target (`confirm`: the database name, for a production connection). */
  apply: (target: CompareSide, statements: string[], mode: ApplyMode, confirm?: string) =>
    api.post<ApplyResult>('/compare/apply', { target, statements, mode, ...(confirm ? { confirm } : {}) }),
}

/** Drivers whose DDL is transactional: the migration runs in one transaction and can be tested (rolled back). */
export const TRANSACTIONAL_DRIVERS: DbDriver[] = ['postgresql', 'sqlite', 'mssql']

/** The drivers the comparison supports (same driver on both sides). */
export const COMPARE_DRIVERS: DbDriver[] = ['postgresql', 'mysql', 'mssql', 'oracle', 'sqlite']

export const canCompare = (driver: DbDriver | null | undefined) => !!driver && COMPARE_DRIVERS.includes(driver)
