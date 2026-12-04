import { describe, expect, it } from 'vitest'
import type { FilterRow, QueryColumn } from '@/stores/editor.store'
import { filteredTableQuery, RAW_FILTER } from '@/lib/query-dialect'
import {
  filtersToText,
  isSafeMongoFilter,
  isSafeSqlClause,
  parseFilterText,
  pushFilterHistory,
  searchFilterHistory,
  type FilterHistoryEntry,
} from '@/lib/table-filters'

const col = (name: string, dataType = 'text'): QueryColumn => ({ name, dataType }) as QueryColumn
const row = (column: string, operator: string, value = ''): FilterRow => ({ column, operator, value })
const sqlCols = [col('Status'), col('age', 'int4'), col('name'), col('deleted_at')]

describe('filters → text', () => {
  it('writes the WHERE clause of the driver', () => {
    const rows = [row('Status', '=', "o'k"), row('age', '>=', '3'), row('deleted_at', 'IS NULL'), row('name', 'IN', 'a, b')]
    expect(filtersToText('postgresql', rows, sqlCols)).toBe(`"Status" = 'o''k' AND age >= '3' AND deleted_at IS NULL AND name IN ('a', 'b')`)
    expect(filtersToText('mysql', [row('my col', 'NOT LIKE', 'a\\b%')], sqlCols)).toBe("`my col` NOT LIKE 'a\\\\b%'")
    expect(filtersToText('mssql', [row('my col', '!=', 'é')], sqlCols)).toBe("[my col] != N'é'")
    expect(filtersToText('postgresql', [], sqlCols)).toBe('')
  })

  it('writes the find filter on MongoDB', () => {
    expect(filtersToText('mongodb', [row('age', 'IN', '1, 2'), row('name', 'NOT LIKE', 'a%')], [col('age', 'int')])).toBe(
      '{ $and: [{ "age": { $in: [1, 2] } }, { "name": { $not: { $regex: "^a.*$" } } }] }',
    )
    expect(filtersToText('mongodb', [], [])).toBe('')
  })
})

describe('text → filters (SQL)', () => {
  const back = (driver: Parameters<typeof parseFilterText>[0], rows: FilterRow[]) =>
    parseFilterText(driver, filtersToText(driver, rows, sqlCols), sqlCols)

  it('gives back the rows it wrote, on every dialect', () => {
    const rows = [row('Status', '=', "it's"), row('age', '<', '5'), row('name', 'NOT IN', 'x, y'), row('deleted_at', 'IS NOT NULL'), row('name', 'LIKE', '%a\\_')]
    for (const driver of ['postgresql', 'mysql', 'mssql', 'oracle', 'sqlite', 'snowflake'] as const) {
      expect(back(driver, rows)).toEqual({ kind: 'rows', rows })
    }
  })

  it('reads hand-written clauses', () => {
    expect(parseFilterText('postgresql', "WHERE status <> 'x' and AGE >= 18 and name ilike 'a%'", sqlCols)).toEqual({
      kind: 'rows',
      rows: [row('Status', '!=', 'x'), row('age', '>=', '18'), row('name', 'ILIKE', 'a%')],
    })
    expect(parseFilterText('postgresql', 'age = -2', sqlCols)).toEqual({ kind: 'rows', rows: [row('age', '=', '-2')] })
    expect(parseFilterText('postgresql', '  ', sqlCols)).toEqual({ kind: 'rows', rows: [] })
  })

  it('keeps other clauses as raw WHERE', () => {
    const raw = (value: string) => ({ kind: 'raw', rows: [{ column: '', operator: RAW_FILTER, value }] })
    expect(parseFilterText('postgresql', "status = 'a' OR age > 3", sqlCols)).toEqual(raw("status = 'a' OR age > 3"))
    expect(parseFilterText('postgresql', 'WHERE lower(name) = \'x\'', sqlCols)).toEqual(raw("lower(name) = 'x'"))
    // An unknown column cannot be a row.
    expect(parseFilterText('postgresql', "nope = 'x'", sqlCols)).toEqual(raw("nope = 'x'"))
    // A value with a comma has no IN row form.
    expect(parseFilterText('postgresql', "name IN ('a,b')", sqlCols)).toEqual(raw("name IN ('a,b')"))
  })

  it('refuses what is not one condition', () => {
    for (const text of ["a = 1; DROP TABLE t", "a = 1 -- x", 'a = 1 /* x */', "a = (1", "a = 1)", "a = 'x"]) {
      expect(parseFilterText('postgresql', text, sqlCols)).toEqual({ kind: 'error' })
    }
    expect(isSafeSqlClause('mysql', 'a = 1 # x')).toBe(false)
    expect(isSafeSqlClause('postgresql', "a = ';--)'")).toBe(true)
  })

  it('applies a raw clause as is, in parentheses next to rows', () => {
    const raw = { column: '', operator: RAW_FILTER, value: 'a = 1 OR b = 2' }
    expect(filteredTableQuery('postgresql', 't', [raw], [])).toBe('SELECT * FROM t WHERE a = 1 OR b = 2')
    expect(filteredTableQuery('postgresql', 't', [raw, row('c', 'IS NULL')], [])).toBe('SELECT * FROM t WHERE (a = 1 OR b = 2) AND c IS NULL')
  })
})

describe('text → filters (MongoDB)', () => {
  const cols = [col('_id', 'objectId'), col('age', 'int'), col('name', 'string'), col('at', 'date')]

  it('gives back the rows it wrote', () => {
    const rows = [
      row('_id', '=', '65f1c0ffee0000000000abcd'), row('age', '>', '3'), row('name', 'ILIKE', 'a.b%'), row('name', 'NOT LIKE', '%x'),
      row('age', 'IN', '1, 2'), row('name', 'IS NOT NULL'), row('at', 'IS NULL'), row('name', '!=', 'z'),
    ]
    expect(parseFilterText('mongodb', filtersToText('mongodb', rows, cols), cols)).toEqual({ kind: 'rows', rows })
  })

  it('reads a plain filter document', () => {
    expect(parseFilterText('mongodb', `{ name: 'bob', age: { $lte: 9 } }`, cols)).toEqual({
      kind: 'rows',
      rows: [row('name', '=', 'bob'), row('age', '<=', '9')],
    })
  })

  it('keeps other filters raw, refuses chained calls', () => {
    // A number on a string field: the rows would write "5".
    expect(parseFilterText('mongodb', '{ "name": 5 }', cols).kind).toBe('raw')
    expect(parseFilterText('mongodb', '{ $or: [{ "age": 1 }, { "age": 2 }] }', cols).kind).toBe('raw')
    expect(parseFilterText('mongodb', '{}).drop({', cols)).toEqual({ kind: 'error' })
    expect(isSafeMongoFilter('{ a: 1 }; db.x.drop()')).toBe(false)
    expect(isSafeMongoFilter('{ a: "}" }')).toBe(true)
  })

  it('applies a raw filter in find()', () => {
    expect(filteredTableQuery('mongodb', 'users', [{ column: '', operator: RAW_FILTER, value: '{ $or: [] }' }], [])).toBe('db.users.find({ $or: [] })')
  })
})

describe('filter history', () => {
  const entry = (text: string, at: number): FilterHistoryEntry => ({ text, filters: [], at })

  it('puts the latest first, once, capped', () => {
    let list: FilterHistoryEntry[] = []
    list = pushFilterHistory(list, entry('a = 1', 1))
    list = pushFilterHistory(list, entry('b = 2', 2))
    list = pushFilterHistory(list, entry('a  =  1', 3))
    expect(list.map((e) => e.at)).toEqual([3, 2])
    expect(pushFilterHistory(list, entry('  ', 4))).toBe(list)
    expect(pushFilterHistory(list, entry('c', 5), 2).map((e) => e.at)).toEqual([5, 3])
  })

  it('searches the text', () => {
    const list = [entry("status = 'A'", 1), entry('age > 3', 2)]
    expect(searchFilterHistory(list, 'STATUS').map((e) => e.at)).toEqual([1])
    expect(searchFilterHistory(list, '')).toBe(list)
  })
})
