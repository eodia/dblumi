import type { SchemaTable } from '@/api/connections'
import {
  emptyGroup,
  emptyModel,
  shortTableName,
  suggestJoins,
  uniqueAlias,
  type Aggregate,
  type JoinType,
  type QbColumn,
  type QbCondition,
  type QbGroup,
  type QbJoin,
  type QbTable,
  type QueryModel,
} from './sql-builder'

/**
 * The notebook the builder edits, step by step like the Insights question
 * builder: a source table and the tables joined to it, filters, a summary
 * (measures by groups), the columns shown, the sort and the limit. Pure:
 * `toModel` turns it into the `QueryModel` that `buildSql` writes.
 */

export type JoinCondition = { leftId: string; leftColumn: string; rightColumn: string }

/** A table joined to the ones before it: `… <type> JOIN table ON left.col = table.col AND …`. */
export type NbJoin = { tableId: string; type: JoinType; conditions: JoinCondition[] }

export type NbMeasure = { id: string; aggregate: Exclude<Aggregate, ''>; tableId: string; column: string; alias: string }
export type NbGroupBy = { id: string; tableId: string; column: string }
export type NbSort = {
  id: string
  target: { kind: 'column'; tableId: string; column: string } | { kind: 'measure'; id: string }
  desc: boolean
}

export type Notebook = {
  /** The source first, then each joined table. */
  tables: QbTable[]
  joins: NbJoin[]
  /** Columns shown per table when nothing is summarized: null = all, [] = none. */
  fields: Record<string, string[] | null>
  filters: QbGroup
  measures: NbMeasure[]
  groups: NbGroupBy[]
  /** Conditions on the measures (HAVING); each condition carries its aggregate. */
  having: QbGroup
  sorts: NbSort[]
  distinct: boolean
  limit: number | null
}

export function emptyNotebook(): Notebook {
  return {
    tables: [], joins: [], fields: {}, filters: emptyGroup('where'), measures: [], groups: [],
    having: emptyGroup('having'), sorts: [], distinct: false, limit: null,
  }
}

export const isSummarized = (nb: Notebook): boolean => nb.measures.length > 0 || nb.groups.length > 0

/** A notebook starting over from `table`. */
export function withSource(table: string, makeId: () => string): Notebook {
  const id = makeId()
  return { ...emptyNotebook(), tables: [{ id, table, alias: '' }], fields: { [id]: null } }
}

/** The likely condition between the placed tables and `table`, read off the foreign keys. */
export function suggestCondition(schema: SchemaTable[], nb: Notebook, table: string): JoinCondition[] {
  const added: QbTable = { id: '__new__', table, alias: '' }
  let n = 0
  return suggestJoins(schema, nb.tables, [], added, () => String(n++)).map((j) => ({
    leftId: j.leftId,
    leftColumn: j.leftColumn,
    rightColumn: j.rightColumn,
  }))
}

export function addJoin(nb: Notebook, table: string, type: JoinType, conditions: JoinCondition[], makeId: () => string): Notebook {
  const qb: QbTable = { id: makeId(), table, alias: uniqueAlias(nb.tables, table) }
  return {
    ...nb,
    tables: [...nb.tables, qb],
    joins: [...nb.joins, { tableId: qb.id, type, conditions }],
    fields: { ...nb.fields, [qb.id]: null },
  }
}

function stripGroup(g: QbGroup, gone: Set<string>): QbGroup {
  return {
    ...g,
    children: g.children
      .filter((c) => c.kind === 'group' || !gone.has(c.tableId))
      .map((c) => (c.kind === 'group' ? stripGroup(c, gone) : c)),
  }
}

/** Removes a joined table, the tables joined through it, and every step citing them. */
export function removeTable(nb: Notebook, tableId: string): Notebook {
  const gone = new Set([tableId])
  for (let changed = true; changed;) {
    changed = false
    for (const j of nb.joins) {
      if (!gone.has(j.tableId) && j.conditions.some((c) => gone.has(c.leftId))) { gone.add(j.tableId); changed = true }
    }
  }
  const measures = nb.measures.filter((m) => !gone.has(m.tableId))
  const kept = new Set(measures.map((m) => m.id))
  const fields = { ...nb.fields }
  for (const id of gone) delete fields[id]
  return {
    ...nb,
    tables: nb.tables.filter((t) => !gone.has(t.id)),
    joins: nb.joins.filter((j) => !gone.has(j.tableId)),
    fields,
    filters: stripGroup(nb.filters, gone),
    measures,
    groups: nb.groups.filter((g) => !gone.has(g.tableId)),
    having: stripGroup(nb.having, gone),
    sorts: nb.sorts.filter((s) => (s.target.kind === 'measure' ? kept.has(s.target.id) : !gone.has(s.target.tableId))),
  }
}

/** Removes a measure, with the sorts and the summary filters on it. */
export function removeMeasure(nb: Notebook, id: string): Notebook {
  const m = nb.measures.find((x) => x.id === id)
  if (!m) return nb
  const same = (c: QbCondition) => c.tableId === m.tableId && c.column === m.column && c.aggregate === m.aggregate
  return {
    ...nb,
    measures: nb.measures.filter((x) => x.id !== id),
    sorts: nb.sorts.filter((s) => !(s.target.kind === 'measure' && s.target.id === id)),
    having: { ...nb.having, children: nb.having.children.filter((c) => c.kind === 'group' || !same(c)) },
  }
}

/** Removes a group, with its sort. */
export function removeGroupBy(nb: Notebook, id: string): Notebook {
  const g = nb.groups.find((x) => x.id === id)
  if (!g) return nb
  return {
    ...nb,
    groups: nb.groups.filter((x) => x.id !== id),
    sorts: nb.sorts.filter((s) => !(s.target.kind === 'column' && s.target.tableId === g.tableId && s.target.column === g.column)),
  }
}

/**
 * Summarizing or not changes what can be sorted on: the sorts that no longer
 * apply go (a plain column once summarized, unless it is a group).
 */
export function pruneSorts(nb: Notebook): Notebook {
  const summarized = isSummarized(nb)
  const sorts = nb.sorts.filter((s) => {
    if (s.target.kind === 'measure') return summarized
    const { tableId, column } = s.target
    return !summarized || nb.groups.some((g) => g.tableId === tableId && g.column === column)
  })
  return sorts.length === nb.sorts.length ? nb : { ...nb, sorts }
}

export const tableLabel = (t: QbTable): string => t.alias.trim() || shortTableName(t.table)

/** The SELECT model of the notebook. */
export function toModel(nb: Notebook): QueryModel {
  const model = emptyModel()
  if (nb.tables.length === 0) return model
  const joins: QbJoin[] = nb.joins.flatMap((j) => j.conditions.map((c, i) => ({
    id: `${j.tableId}:${i}`, leftId: c.leftId, leftColumn: c.leftColumn, rightId: j.tableId, rightColumn: c.rightColumn, type: j.type,
  })))
  const columns: QbColumn[] = []
  const col = (tableId: string, column: string, aggregate: Aggregate = '', alias = ''): QbColumn => ({
    id: `${tableId}:${aggregate}:${column}:${columns.length}`, tableId, column, alias, aggregate, sort: '', sortOrder: 0, output: true,
  })
  const summarized = isSummarized(nb)
  const measureCols = new Map<string, QbColumn>()
  if (summarized) {
    for (const g of nb.groups) columns.push(col(g.tableId, g.column))
    for (const m of nb.measures) {
      const c = col(m.tableId, m.column, m.aggregate, m.alias)
      measureCols.set(m.id, c)
      columns.push(c)
    }
  } else if (nb.tables.some((t) => nb.fields[t.id] !== null && nb.fields[t.id] !== undefined)) {
    for (const t of nb.tables) {
      const f = nb.fields[t.id]
      if (f === null || f === undefined) columns.push(col(t.id, '*'))
      else for (const name of f) columns.push(col(t.id, name))
    }
  }
  nb.sorts.forEach((s, i) => {
    let c: QbColumn | undefined
    if (s.target.kind === 'measure') c = measureCols.get(s.target.id)
    else {
      const { tableId, column } = s.target
      c = columns.find((x) => !x.aggregate && x.tableId === tableId && x.column === column)
      if (!c && !summarized) {
        c = { ...col(tableId, column), output: false }
        columns.push(c)
      }
    }
    if (c && !c.sort) { c.sort = s.desc ? 'DESC' : 'ASC'; c.sortOrder = i + 1 }
  })
  return {
    tables: nb.tables,
    joins,
    columns,
    where: nb.filters,
    having: summarized ? nb.having : emptyGroup('having'),
    // Groups without a measure: the distinct combinations.
    distinct: summarized ? nb.measures.length === 0 && nb.groups.length > 0 : nb.distinct,
    limit: nb.limit,
  }
}
