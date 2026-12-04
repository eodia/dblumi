import type { DbDriver, SchemaTable } from '@/api/connections'
import { quoteIdent, sqlString, tableRef } from '@/lib/query-dialect'

/**
 * Model of the visual query builder and the SELECT it stands for. Pure: no
 * React, no store — everything the canvas and the grids edit lives in a
 * `QueryModel`, and `buildSql` turns it into the connection's dialect.
 */

export type JoinType = 'INNER' | 'LEFT' | 'RIGHT' | 'FULL'
export type Aggregate = '' | 'COUNT' | 'COUNT_DISTINCT' | 'SUM' | 'AVG' | 'MIN' | 'MAX'
export type SortDir = '' | 'ASC' | 'DESC'
export type Operator =
  | '=' | '<>' | '<' | '<=' | '>' | '>='
  | 'LIKE' | 'NOT LIKE' | 'IN' | 'NOT IN'
  | 'IS NULL' | 'IS NOT NULL' | 'BETWEEN' | 'NOT BETWEEN'

/** A table placed on the canvas. `table` is the schema API name (`schema.table` outside the default schema). */
export type QbTable = { id: string; table: string; alias: string }

/** `left.leftColumn = right.rightColumn`; the type reads "left <type> JOIN right". */
export type QbJoin = { id: string; leftId: string; leftColumn: string; rightId: string; rightColumn: string; type: JoinType }

/** A selected column. `column` may be `*` (all columns, or COUNT(*)). */
export type QbColumn = {
  id: string
  tableId: string
  column: string
  alias: string
  aggregate: Aggregate
  sort: SortDir
  /** Position in ORDER BY (lower first); ties keep the grid order. */
  sortOrder: number
  /** False: used for sorting only, not in the SELECT list. */
  output: boolean
}

export type QbCondition = {
  kind: 'cond'
  id: string
  tableId: string
  column: string
  /** HAVING conditions compare an aggregate. */
  aggregate: Aggregate
  operator: Operator
  value: string
  /** Upper bound of BETWEEN. */
  value2: string
  /** Column type when known, to write numbers and booleans unquoted. */
  dataType?: string | undefined
}

export type QbGroup = { kind: 'group'; id: string; combinator: 'AND' | 'OR'; children: Array<QbCondition | QbGroup> }

export type QueryModel = {
  tables: QbTable[]
  joins: QbJoin[]
  columns: QbColumn[]
  where: QbGroup
  having: QbGroup
  distinct: boolean
  limit: number | null
}

export const AGGREGATES: Aggregate[] = ['', 'COUNT', 'COUNT_DISTINCT', 'SUM', 'AVG', 'MIN', 'MAX']
export const OPERATORS: Operator[] = ['=', '<>', '<', '<=', '>', '>=', 'LIKE', 'NOT LIKE', 'IN', 'NOT IN', 'IS NULL', 'IS NOT NULL', 'BETWEEN', 'NOT BETWEEN']

/** MySQL has no FULL OUTER JOIN. */
export function joinTypesFor(driver: DbDriver | undefined): JoinType[] {
  return driver === 'mysql' ? ['INNER', 'LEFT', 'RIGHT'] : ['INNER', 'LEFT', 'RIGHT', 'FULL']
}

export function emptyGroup(id: string, combinator: 'AND' | 'OR' = 'AND'): QbGroup {
  return { kind: 'group', id, combinator, children: [] }
}

export function emptyModel(): QueryModel {
  return { tables: [], joins: [], columns: [], where: emptyGroup('where'), having: emptyGroup('having'), distinct: false, limit: null }
}

export const operatorArity = (op: Operator): 0 | 1 | 2 =>
  op === 'IS NULL' || op === 'IS NOT NULL' ? 0 : op === 'BETWEEN' || op === 'NOT BETWEEN' ? 2 : 1

// ── References ───────────────────────────────────

/** Bare table name (`sales.orders` → `orders`). */
export function shortTableName(name: string): string {
  const dot = name.lastIndexOf('.')
  return dot >= 0 ? name.slice(dot + 1) : name
}

/** How the columns of a placed table are qualified: its alias, or the table itself. */
function qualifier(driver: DbDriver | undefined, t: QbTable): string {
  return t.alias.trim() ? quoteIdent(driver, t.alias.trim()) : tableRef(driver, t.table)
}

function columnRef(driver: DbDriver | undefined, tables: Map<string, QbTable>, tableId: string, column: string): string | null {
  const t = tables.get(tableId)
  if (!t || !column) return null
  return column === '*' ? `${qualifier(driver, t)}.*` : `${qualifier(driver, t)}.${quoteIdent(driver, column)}`
}

function aggregateExpr(driver: DbDriver | undefined, tables: Map<string, QbTable>, tableId: string, column: string, aggregate: Aggregate): string | null {
  if (!tables.has(tableId)) return null
  if ((aggregate === 'COUNT' || aggregate === 'COUNT_DISTINCT') && column === '*') return 'COUNT(*)'
  const ref = columnRef(driver, tables, tableId, column)
  if (!ref) return null
  if (!aggregate) return ref
  if (column === '*') return null // SUM(t.*) is not a thing
  if (aggregate === 'COUNT_DISTINCT') return `COUNT(DISTINCT ${ref})`
  return `${aggregate}(${ref})`
}

// ── Literals ─────────────────────────────────────

const NUMERIC_TYPE = /int|serial|numeric|decimal|number|float|double|real|money/i
const BOOLEAN_TYPE = /^(bool|boolean|bit)$/i
const NUMBER = /^-?(\d+(\.\d*)?|\.\d+)([eE][-+]?\d+)?$/

/**
 * Literal for a value typed in the conditions grid. Numbers stay unquoted when
 * the column is numeric (or its type unknown); booleans follow the dialect
 * (SQL Server, Oracle and SQLite compare them as 1/0). Anything else is a
 * string literal, escaped per dialect.
 */
export function valueLiteral(driver: DbDriver | undefined, raw: string, dataType?: string): string {
  const text = raw.trim()
  if (/^null$/i.test(text)) return 'NULL'
  const numeric = dataType ? NUMERIC_TYPE.test(dataType) : true
  if (numeric && NUMBER.test(text)) return text
  if (dataType && BOOLEAN_TYPE.test(dataType.trim()) && /^(true|false)$/i.test(text)) {
    const yes = text.toLowerCase() === 'true'
    if (driver === 'mssql' || driver === 'oracle' || driver === 'sqlite' || dataType.trim().toLowerCase() === 'bit') return yes ? '1' : '0'
    return yes ? 'TRUE' : 'FALSE'
  }
  return sqlString(driver, raw)
}

/** Splits an IN list on commas, keeping commas inside quotes ('a,b', "x"). */
export function splitList(raw: string): string[] {
  const out: string[] = []
  let cur = ''
  let quote: string | null = null
  for (let i = 0; i < raw.length; i++) {
    const ch = raw[i]!
    if (quote) {
      if (ch === quote && raw[i + 1] === quote) { cur += ch; i++ } else if (ch === quote) quote = null
      else cur += ch
    } else if (ch === "'" || ch === '"') quote = ch
    else if (ch === ',') { out.push(cur.trim()); cur = '' } else cur += ch
  }
  out.push(cur.trim())
  return out.filter((s) => s !== '')
}

// ── Conditions ───────────────────────────────────

function conditionSql(driver: DbDriver | undefined, tables: Map<string, QbTable>, c: QbCondition, withAggregate: boolean): string | null {
  const aggregate = withAggregate ? c.aggregate : ''
  const left = aggregateExpr(driver, tables, c.tableId, c.column, aggregate)
  if (!left || (c.column === '*' && !aggregate)) return null
  const type = aggregate === 'COUNT' || aggregate === 'COUNT_DISTINCT' ? 'integer' : c.dataType
  const lit = (v: string) => valueLiteral(driver, v, type)
  switch (c.operator) {
    case 'IS NULL':
    case 'IS NOT NULL':
      return `${left} ${c.operator}`
    case 'BETWEEN':
    case 'NOT BETWEEN':
      if (!c.value.trim() || !c.value2.trim()) return null
      return `${left} ${c.operator} ${lit(c.value)} AND ${lit(c.value2)}`
    case 'IN':
    case 'NOT IN': {
      const items = splitList(c.value)
      if (items.length === 0) return null
      return `${left} ${c.operator} (${items.map(lit).join(', ')})`
    }
    case 'LIKE':
    case 'NOT LIKE':
      if (c.value === '') return null
      return `${left} ${c.operator} ${sqlString(driver, c.value)}`
    default:
      if (c.value.trim() === '') return null
      return `${left} ${c.operator} ${lit(c.value)}`
  }
}

/** A group's SQL, or null when it holds no complete condition. */
function groupSql(driver: DbDriver | undefined, tables: Map<string, QbTable>, g: QbGroup, withAggregate: boolean, nested = false): string | null {
  const parts = g.children
    .map((ch) => (ch.kind === 'group' ? groupSql(driver, tables, ch, withAggregate, true) : conditionSql(driver, tables, ch, withAggregate)))
    .filter((s): s is string => !!s)
  if (parts.length === 0) return null
  const joined = parts.join(` ${g.combinator} `)
  return nested && parts.length > 1 ? `(${joined})` : joined
}

// ── FROM ─────────────────────────────────────────

const FLIP: Record<JoinType, JoinType> = { INNER: 'INNER', LEFT: 'RIGHT', RIGHT: 'LEFT', FULL: 'FULL' }

function tableSource(driver: DbDriver | undefined, t: QbTable): string {
  // Table aliases without AS: Oracle refuses `FROM t AS a`.
  const alias = t.alias.trim()
  return alias ? `${tableRef(driver, t.table)} ${quoteIdent(driver, alias)}` : tableRef(driver, t.table)
}

/**
 * FROM clause: the first table, then every table reachable through a join
 * (all the links between the new table and the tables already placed go in
 * its ON), then the unlinked ones as CROSS JOIN.
 */
function fromSql(driver: DbDriver | undefined, model: QueryModel, tables: Map<string, QbTable>): string[] {
  const valid = model.joins.filter((j) => tables.has(j.leftId) && tables.has(j.rightId) && j.leftId !== j.rightId && j.leftColumn && j.rightColumn)
  const [first, ...rest] = model.tables
  if (!first) return []
  const placed = new Set([first.id])
  const lines = [`FROM ${tableSource(driver, first)}`]
  let pending = rest.slice()
  while (pending.length > 0) {
    let next: QbTable | undefined
    let type: JoinType = 'INNER'
    for (const j of valid) {
      if (placed.has(j.leftId) && !placed.has(j.rightId)) { next = tables.get(j.rightId); type = j.type; break }
      if (placed.has(j.rightId) && !placed.has(j.leftId)) { next = tables.get(j.leftId); type = FLIP[j.type]; break }
    }
    if (!next) {
      next = pending[0]!
      lines.push(`  CROSS JOIN ${tableSource(driver, next)}`)
    } else {
      const id = next.id
      const on = valid
        .filter((j) => (j.leftId === id && placed.has(j.rightId)) || (j.rightId === id && placed.has(j.leftId)))
        .map((j) => {
          // Placed side first: `o.id = i.order_id`.
          const [a, ca, b, cb] = j.rightId === id
            ? [j.leftId, j.leftColumn, j.rightId, j.rightColumn]
            : [j.rightId, j.rightColumn, j.leftId, j.leftColumn]
          return `${columnRef(driver, tables, a, ca)} = ${columnRef(driver, tables, b, cb)}`
        })
      lines.push(`  ${type} JOIN ${tableSource(driver, next)} ON ${on.join(' AND ')}`)
    }
    const placedId = next.id
    placed.add(placedId)
    pending = pending.filter((t) => t.id !== placedId)
  }
  return lines
}

// ── SELECT ───────────────────────────────────────

/** The SELECT the model stands for, in the dialect of `driver`. Empty when no table is placed. */
export function buildSql(driver: DbDriver | undefined, model: QueryModel): string {
  if (model.tables.length === 0) return ''
  const tables = new Map(model.tables.map((t) => [t.id, t]))
  const cols = model.columns.filter((c) => tables.has(c.tableId) && c.column)
  const exprOf = (c: QbColumn) => aggregateExpr(driver, tables, c.tableId, c.column, c.aggregate)

  const selectList = cols
    .filter((c) => c.output)
    .map((c) => {
      const expr = exprOf(c)
      if (!expr) return null
      const alias = c.alias.trim()
      // `t.*` cannot be aliased.
      return alias && !(c.column === '*' && !c.aggregate) ? `${expr} AS ${quoteIdent(driver, alias)}` : expr
    })
    .filter((s): s is string => !!s)

  const limit = model.limit !== null && Number.isFinite(model.limit) && model.limit >= 0 ? Math.floor(model.limit) : null
  const top = limit !== null && driver === 'mssql' ? ` TOP ${limit}` : ''
  const head = `SELECT${model.distinct ? ' DISTINCT' : ''}${top}`
  const lines: string[] = []
  if (selectList.length === 0) lines.push(`${head} *`)
  else lines.push(head, selectList.map((s, i) => `  ${s}${i < selectList.length - 1 ? ',' : ''}`).join('\n'))

  lines.push(...fromSql(driver, model, tables))

  const where = groupSql(driver, tables, model.where, false)
  if (where) lines.push(`WHERE ${where}`)

  // GROUP BY every plain column as soon as an aggregate is used (selected, sorted or in HAVING).
  const hasAggregate = cols.some((c) => c.aggregate && (c.output || c.sort))
  const having = groupSql(driver, tables, model.having, true)
  if (hasAggregate || having) {
    const groupBy: string[] = []
    for (const c of cols) {
      if (c.aggregate || c.column === '*' || !(c.output || c.sort)) continue
      const expr = exprOf(c)
      if (expr && !groupBy.includes(expr)) groupBy.push(expr)
    }
    if (groupBy.length > 0) lines.push(`GROUP BY ${groupBy.join(', ')}`)
  }
  if (having) lines.push(`HAVING ${having}`)

  const sorted = cols
    .map((c, i) => ({ c, i }))
    .filter(({ c }) => c.sort && !(c.column === '*' && !c.aggregate))
    .sort((a, b) => a.c.sortOrder - b.c.sortOrder || a.i - b.i)
    .map(({ c }) => {
      const expr = exprOf(c)
      return expr ? `${expr} ${c.sort}` : null
    })
    .filter((s): s is string => !!s)
  if (sorted.length > 0) lines.push(`ORDER BY ${sorted.join(', ')}`)

  if (limit !== null && driver !== 'mssql') {
    lines.push(driver === 'oracle' ? `FETCH FIRST ${limit} ROWS ONLY` : `LIMIT ${limit}`)
  }
  return lines.join('\n')
}

// ── Foreign keys → joins ─────────────────────────

/** The schema table a foreign key points to (its name may or may not carry the schema). */
export function referencedTable(all: SchemaTable[], fk: { referencedDatabase: string; referencedTable: string }): SchemaTable | undefined {
  const ref = fk.referencedTable
  return all.find((t) => t.name === ref)
    ?? (fk.referencedDatabase ? all.find((t) => t.name === `${fk.referencedDatabase}.${ref}`) : undefined)
    ?? all.find((t) => shortTableName(t.name) === ref && (!fk.referencedDatabase || !t.schema || t.schema === fk.referencedDatabase))
}

/**
 * Joins suggested when `added` lands on the canvas: one per foreign key column
 * pair between it and the first table already there it is linked to (either
 * direction). Pairs already joined are skipped. `makeId` keeps this pure.
 */
export function suggestJoins(
  schema: SchemaTable[],
  placed: QbTable[],
  joins: QbJoin[],
  added: QbTable,
  makeId: () => string,
): QbJoin[] {
  const byName = (name: string) => schema.find((t) => t.name === name)
  const linked = (a: string, b: string) => joins.some((j) => (j.leftId === a && j.rightId === b) || (j.leftId === b && j.rightId === a))
  const addedSchema = byName(added.table)
  for (const other of placed) {
    if (other.id === added.id || linked(other.id, added.id)) continue
    const out: QbJoin[] = []
    for (const fk of addedSchema?.foreignKeys ?? []) {
      if (referencedTable(schema, fk)?.name !== other.table) continue
      fk.fields.forEach((f, i) => {
        const rf = fk.referencedFields[i]
        if (rf) out.push({ id: makeId(), leftId: other.id, leftColumn: rf, rightId: added.id, rightColumn: f, type: 'INNER' })
      })
    }
    for (const fk of byName(other.table)?.foreignKeys ?? []) {
      if (referencedTable(schema, fk)?.name !== added.table) continue
      fk.fields.forEach((f, i) => {
        const rf = fk.referencedFields[i]
        if (rf) out.push({ id: makeId(), leftId: other.id, leftColumn: f, rightId: added.id, rightColumn: rf, type: 'INNER' })
      })
    }
    // A table placed twice must not be joined to both copies.
    if (out.length > 0) return out
  }
  return []
}

/** An alias free on the canvas for a table placed a second time (`orders` → `orders2`); '' the first time. */
export function uniqueAlias(placed: QbTable[], table: string): string {
  if (!placed.some((t) => t.table === table)) return ''
  const base = shortTableName(table).replace(/[^A-Za-z0-9_]/g, '_')
  const used = new Set(placed.map((t) => (t.alias.trim() || shortTableName(t.table)).toLowerCase()))
  for (let n = 2; ; n++) if (!used.has(`${base}${n}`.toLowerCase())) return `${base}${n}`
}
