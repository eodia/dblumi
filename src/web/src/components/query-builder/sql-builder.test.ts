import { describe, it, expect } from 'vitest'
import type { SchemaTable } from '@/api/connections'
import {
  buildSql,
  emptyGroup,
  emptyModel,
  joinTypesFor,
  splitList,
  suggestJoins,
  uniqueAlias,
  valueLiteral,
  type QbColumn,
  type QbCondition,
  type QbGroup,
  type QueryModel,
} from './sql-builder'

const col = (tableId: string, column: string, extra: Partial<QbColumn> = {}): QbColumn => ({
  id: `${tableId}.${column}`, tableId, column, alias: '', aggregate: '', sort: '', sortOrder: 0, output: true, ...extra,
})

const cond = (tableId: string, column: string, operator: QbCondition['operator'], value = '', extra: Partial<QbCondition> = {}): QbCondition => ({
  kind: 'cond', id: `${column}${operator}${value}`, tableId, column, aggregate: '', operator, value, value2: '', ...extra,
})

const group = (combinator: 'AND' | 'OR', ...children: QbGroup['children']): QbGroup => ({ ...emptyGroup('g'), combinator, children })

const model = (patch: Partial<QueryModel>): QueryModel => ({ ...emptyModel(), ...patch })

const ordersItems = (): QueryModel => model({
  tables: [{ id: 'o', table: 'orders', alias: 'o' }, { id: 'i', table: 'order_items', alias: 'i' }],
  joins: [{ id: 'j', leftId: 'o', leftColumn: 'id', rightId: 'i', rightColumn: 'order_id', type: 'LEFT' }],
})

describe('buildSql', () => {
  it('is empty without tables and selects * without columns', () => {
    expect(buildSql('postgresql', emptyModel())).toBe('')
    expect(buildSql('postgresql', model({ tables: [{ id: 'a', table: 'users', alias: '' }] }))).toBe('SELECT *\nFROM users')
  })

  it('writes joins with aliases, without AS on tables', () => {
    const m = { ...ordersItems(), columns: [col('o', 'id'), col('i', 'qty', { alias: 'quantity' })] }
    expect(buildSql('postgresql', m)).toBe([
      'SELECT',
      '  o.id,',
      '  i.qty AS quantity',
      'FROM orders o',
      '  LEFT JOIN order_items i ON o.id = i.order_id',
    ].join('\n'))
  })

  it('flips the join type when the link was drawn from the later table', () => {
    const m = model({
      tables: [{ id: 'i', table: 'order_items', alias: '' }, { id: 'o', table: 'orders', alias: '' }],
      joins: [{ id: 'j', leftId: 'o', leftColumn: 'id', rightId: 'i', rightColumn: 'order_id', type: 'LEFT' }],
    })
    expect(buildSql('postgresql', m)).toContain('RIGHT JOIN orders ON order_items.order_id = orders.id')
  })

  it('merges several links between two tables in one ON, and CROSS JOINs unlinked tables', () => {
    const m = model({
      tables: [{ id: 'a', table: 'a', alias: '' }, { id: 'b', table: 'b', alias: '' }, { id: 'c', table: 'c', alias: '' }],
      joins: [
        { id: '1', leftId: 'a', leftColumn: 'x', rightId: 'b', rightColumn: 'x', type: 'INNER' },
        { id: '2', leftId: 'a', leftColumn: 'y', rightId: 'b', rightColumn: 'y', type: 'INNER' },
      ],
    })
    expect(buildSql('sqlite', m)).toBe('SELECT *\nFROM a\n  INNER JOIN b ON a.x = b.x AND a.y = b.y\n  CROSS JOIN c')
  })

  it('chains joins through intermediate tables', () => {
    const m = model({
      tables: [{ id: 'a', table: 'a', alias: '' }, { id: 'c', table: 'c', alias: '' }, { id: 'b', table: 'b', alias: '' }],
      joins: [
        { id: '1', leftId: 'b', leftColumn: 'c_id', rightId: 'c', rightColumn: 'id', type: 'FULL' },
        { id: '2', leftId: 'a', leftColumn: 'id', rightId: 'b', rightColumn: 'a_id', type: 'INNER' },
      ],
    })
    expect(buildSql('postgresql', m)).toBe('SELECT *\nFROM a\n  INNER JOIN b ON a.id = b.a_id\n  FULL JOIN c ON b.c_id = c.id')
  })

  it('groups by the plain columns when aggregating, with HAVING and ORDER BY', () => {
    const m = {
      ...ordersItems(),
      columns: [
        col('o', 'customer'),
        col('i', 'qty', { aggregate: 'SUM', alias: 'total', sort: 'DESC', sortOrder: 1 }),
        col('i', '*', { aggregate: 'COUNT', alias: 'n' }),
        col('o', 'created_at', { output: false, sort: 'ASC', sortOrder: 2 }),
      ] satisfies QbColumn[],
      having: group('AND', cond('i', '*', '>', '2', { aggregate: 'COUNT' })),
    }
    expect(buildSql('postgresql', m)).toBe([
      'SELECT',
      '  o.customer,',
      '  SUM(i.qty) AS total,',
      '  COUNT(*) AS n',
      'FROM orders o',
      '  LEFT JOIN order_items i ON o.id = i.order_id',
      'GROUP BY o.customer, o.created_at',
      'HAVING COUNT(*) > 2',
      'ORDER BY SUM(i.qty) DESC, o.created_at ASC',
    ].join('\n'))
  })

  it('writes COUNT(DISTINCT …) and no GROUP BY without plain columns', () => {
    const m = model({
      tables: [{ id: 'u', table: 'users', alias: '' }],
      columns: [col('u', 'country', { aggregate: 'COUNT_DISTINCT' })],
    })
    expect(buildSql('mysql', m)).toBe('SELECT\n  COUNT(DISTINCT users.country)\nFROM users')
  })

  it('nests WHERE groups with parentheses and skips incomplete conditions', () => {
    const m = model({
      tables: [{ id: 'u', table: 'users', alias: 'u' }],
      where: group('AND',
        cond('u', 'active', '=', 'true', { dataType: 'boolean' }),
        group('OR', cond('u', 'age', 'BETWEEN', '18', { value2: '30', dataType: 'integer' }), cond('u', 'email', 'IS NULL')),
        group('OR', cond('u', 'name', 'LIKE', 'Jo%')),
        cond('u', 'city', '='), // no value: ignored
        cond('u', 'id', 'IN', '1, 2,3', { dataType: 'int' }),
        cond('u', 'tag', 'NOT IN', "a, 'b,c'", { dataType: 'text' }),
      ),
    })
    expect(buildSql('postgresql', m)).toBe(
      "SELECT *\nFROM users u\nWHERE u.active = TRUE AND (u.age BETWEEN 18 AND 30 OR u.email IS NULL) AND u.name LIKE 'Jo%' AND u.id IN (1, 2, 3) AND u.tag NOT IN ('a', 'b,c')",
    )
  })

  it('applies DISTINCT and the row limit per dialect', () => {
    const base = model({ tables: [{ id: 'u', table: 'users', alias: '' }], columns: [col('u', 'name')], distinct: true, limit: 10 })
    expect(buildSql('postgresql', base)).toBe('SELECT DISTINCT\n  users.name\nFROM users\nLIMIT 10')
    expect(buildSql('mysql', base)).toMatch(/LIMIT 10$/)
    expect(buildSql('sqlite', base)).toMatch(/LIMIT 10$/)
    expect(buildSql('trino', base)).toMatch(/LIMIT 10$/)
    expect(buildSql('snowflake', base)).toMatch(/LIMIT 10$/)
    expect(buildSql('mssql', base)).toBe('SELECT DISTINCT TOP 10\n  users.name\nFROM users')
    expect(buildSql('oracle', { ...base, tables: [{ id: 'u', table: 'USERS', alias: '' }], columns: [col('u', 'NAME')] }))
      .toBe('SELECT DISTINCT\n  USERS.NAME\nFROM USERS\nFETCH FIRST 10 ROWS ONLY')
    expect(buildSql('mssql', { ...base, distinct: false, columns: [] })).toBe('SELECT TOP 10 *\nFROM users')
  })

  it('quotes identifiers per dialect', () => {
    const m = model({
      tables: [{ id: 'o', table: 'sales.Order Items', alias: 'Oi' }],
      columns: [col('o', 'user', { alias: 'Who' })],
    })
    expect(buildSql('postgresql', m)).toBe('SELECT\n  "Oi"."user" AS "Who"\nFROM sales."Order Items" "Oi"')
    expect(buildSql('mysql', { ...m, tables: [{ id: 'o', table: 'Order Items', alias: 'Oi' }] }))
      .toBe('SELECT\n  Oi.`user` AS Who\nFROM `Order Items` Oi')
    expect(buildSql('mssql', m)).toBe('SELECT\n  Oi.[user] AS Who\nFROM sales.[Order Items] Oi')
    expect(buildSql('oracle', m)).toBe('SELECT\n  "Oi"."user" AS "Who"\nFROM "sales.Order Items" "Oi"')
  })

  it('qualifies by table name when there is no alias', () => {
    const m = model({ tables: [{ id: 't', table: 'Sales.Orders', alias: '' }], columns: [col('t', 'Id')] })
    expect(buildSql('mssql', m)).toBe('SELECT\n  Sales.Orders.Id\nFROM Sales.Orders')
  })
})

describe('valueLiteral', () => {
  it('keeps numbers bare for numeric or unknown types only', () => {
    expect(valueLiteral('postgresql', '42')).toBe('42')
    expect(valueLiteral('postgresql', '-3.5', 'numeric(10,2)')).toBe('-3.5')
    expect(valueLiteral('postgresql', '0123', 'varchar')).toBe("'0123'")
    expect(valueLiteral('postgresql', '1e3')).toBe('1e3')
    expect(valueLiteral('postgresql', '12abc')).toBe("'12abc'")
  })

  it('escapes strings per dialect', () => {
    expect(valueLiteral('postgresql', "O'Brien", 'text')).toBe("'O''Brien'")
    expect(valueLiteral('mysql', 'C:\\path', 'text')).toBe("'C:\\\\path'")
    expect(valueLiteral('mssql', 'é', 'nvarchar')).toBe("N'é'")
    expect(valueLiteral('sqlite', "a'b\\c", 'text')).toBe("'a''b\\c'")
  })

  it('writes NULL and booleans per dialect', () => {
    expect(valueLiteral('postgresql', 'null', 'text')).toBe('NULL')
    expect(valueLiteral('postgresql', 'true', 'boolean')).toBe('TRUE')
    expect(valueLiteral('mysql', 'False', 'bool')).toBe('FALSE')
    expect(valueLiteral('mssql', 'true', 'bit')).toBe('1')
    expect(valueLiteral('sqlite', 'false', 'boolean')).toBe('0')
    expect(valueLiteral('postgresql', 'true', 'text')).toBe("'true'")
  })
})

describe('helpers', () => {
  it('splits IN lists, honouring quotes', () => {
    expect(splitList("1, 2 ,3")).toEqual(['1', '2', '3'])
    expect(splitList("'a,b', \"it''s\", c")).toEqual(['a,b', "it''s", 'c'])
    expect(splitList("'it''s'")).toEqual(["it's"])
    expect(splitList(' , ')).toEqual([])
  })

  it('offers FULL joins except on MySQL', () => {
    expect(joinTypesFor('mysql')).not.toContain('FULL')
    expect(joinTypesFor('postgresql')).toContain('FULL')
  })

  it('aliases a table placed twice', () => {
    const placed = [{ id: '1', table: 'sales.orders', alias: '' }]
    expect(uniqueAlias([], 'orders')).toBe('')
    expect(uniqueAlias(placed, 'sales.orders')).toBe('orders2')
    expect(uniqueAlias([...placed, { id: '2', table: 'sales.orders', alias: 'orders2' }], 'sales.orders')).toBe('orders3')
  })
})

describe('suggestJoins', () => {
  const schema: SchemaTable[] = [
    { name: 'customers', columns: [] },
    {
      name: 'orders',
      columns: [],
      foreignKeys: [{ name: 'fk_c', fields: ['customer_id'], referencedDatabase: 'public', referencedTable: 'customers', referencedFields: ['id'], onDelete: 'NO ACTION', onUpdate: 'NO ACTION' }],
    },
    {
      name: 'sales.lines',
      schema: 'sales',
      columns: [],
      foreignKeys: [{ name: 'fk_o', fields: ['a', 'b'], referencedDatabase: 'sales', referencedTable: 'heads', referencedFields: ['x', 'y'], onDelete: '', onUpdate: '' }],
    },
    { name: 'sales.heads', schema: 'sales', columns: [] },
  ]
  let n = 0
  const id = () => `j${++n}`

  it('suggests a join from a foreign key in either direction', () => {
    const c = { id: 'c', table: 'customers', alias: '' }
    const o = { id: 'o', table: 'orders', alias: '' }
    expect(suggestJoins(schema, [c], [], o, id)).toEqual([
      { id: expect.any(String), leftId: 'c', leftColumn: 'id', rightId: 'o', rightColumn: 'customer_id', type: 'INNER' },
    ])
    expect(suggestJoins(schema, [o], [], c, id)).toEqual([
      { id: expect.any(String), leftId: 'o', leftColumn: 'customer_id', rightId: 'c', rightColumn: 'id', type: 'INNER' },
    ])
  })

  it('resolves schema-qualified targets and composite keys, and skips linked pairs', () => {
    const h = { id: 'h', table: 'sales.heads', alias: '' }
    const l = { id: 'l', table: 'sales.lines', alias: '' }
    const joins = suggestJoins(schema, [h], [], l, id)
    expect(joins.map((j) => `${j.leftColumn}=${j.rightColumn}`)).toEqual(['x=a', 'y=b'])
    expect(suggestJoins(schema, [h], joins, l, id)).toEqual([])
  })
})
