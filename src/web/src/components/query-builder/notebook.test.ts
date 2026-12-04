import { describe, it, expect } from 'vitest'
import { buildSql, emptyGroup } from './sql-builder'
import { addJoin, removeTable, toModel, withSource, type Notebook } from './notebook'

let n = 0
const id = () => `t${++n}`
const raw = (nb: Notebook) => buildSql('postgresql', toModel(nb))
const sql = (nb: Notebook) => raw(nb).replace(/\s+/g, ' ')

const ordersCustomers = (): Notebook => {
  n = 0
  const nb = withSource('orders', id)
  return addJoin(nb, 'customers', 'LEFT', [{ leftId: 't1', leftColumn: 'customer_id', rightColumn: 'id' }], id)
}

describe('notebook toModel', () => {
  it('selects everything while no column is narrowed', () => {
    expect(sql(ordersCustomers())).toBe('SELECT * FROM orders LEFT JOIN customers ON orders.customer_id = customers.id')
  })

  it('keeps t.* for untouched tables once one table is narrowed', () => {
    const nb = ordersCustomers()
    const out = sql({ ...nb, fields: { ...nb.fields, t2: ['name'] } })
    expect(out).toContain('orders.*')
    expect(out).toContain('customers.name')
    expect(out).not.toContain('customers.*')
  })

  it('groups by the dimensions when there is a measure', () => {
    const nb = ordersCustomers()
    const out = sql({
      ...nb,
      measures: [{ id: 'm', aggregate: 'COUNT', tableId: 't1', column: '*', alias: 'total' }],
      groups: [{ id: 'g', tableId: 't2', column: 'name' }],
      sorts: [{ id: 's', target: { kind: 'measure', id: 'm' }, desc: true }],
    })
    expect(out).toMatch(/^SELECT customers\.name, COUNT\(\*\) AS total/)
    expect(out).toContain('GROUP BY customers.name')
    expect(out).toContain('ORDER BY COUNT(*) DESC')
  })

  it('uses DISTINCT for dimensions without a measure', () => {
    const nb = ordersCustomers()
    expect(sql({ ...nb, groups: [{ id: 'g', tableId: 't2', column: 'name' }] })).toMatch(/^SELECT DISTINCT customers\.name/)
  })

  it('removes the steps citing a removed table', () => {
    const nb = ordersCustomers()
    const out = removeTable({
      ...nb,
      groups: [{ id: 'g', tableId: 't2', column: 'name' }],
      filters: { ...emptyGroup('f'), children: [{ kind: 'cond', id: 'c', tableId: 't2', column: 'name', operator: '=', value: 'x', value2: '', aggregate: '' }] },
      sorts: [{ id: 's', target: { kind: 'column', tableId: 't2', column: 'name' }, desc: false }],
    }, 't2')
    expect(out.tables.map((t) => t.table)).toEqual(['orders'])
    expect(out.groups).toEqual([])
    expect(out.filters.children).toEqual([])
    expect(out.sorts).toEqual([])
    expect(sql(out)).toBe('SELECT * FROM orders')
  })
})