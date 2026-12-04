import { describe, expect, it } from 'vitest'
import type { DataGrant } from '@/api/permissions'
import { adminAccessOf, can, groupLevel, inheritedLevel, ownGrant, tableScope } from './permissions'

const grant = (g: Partial<DataGrant> & Pick<DataGrant, 'access'>): DataGrant => ({
  group: 'g1',
  connection: 'c1',
  database: null,
  schema: null,
  table: null,
  ...g,
})

describe('adminAccessOf', () => {
  it('opens the administration only to admin-screen rights', () => {
    expect(adminAccessOf({ isAdmin: false, rights: ['create_connections', 'generate_data'] }).any).toBe(false)
    expect(adminAccessOf({ isAdmin: false, rights: ['manage_permissions'] })).toEqual({ users: false, connections: false, permissions: true, any: true })
    expect(adminAccessOf({ isAdmin: true, rights: [] }).any).toBe(true)
  })
})

describe('can', () => {
  it('gives every right to administrators and only held ones to others', () => {
    expect(can({ isAdmin: true, rights: [] }, 'manage_users')).toBe(true)
    expect(can({ isAdmin: false, rights: ['generate_data'] }, 'generate_data')).toBe(true)
    expect(can({ isAdmin: false, rights: ['generate_data'] }, 'manage_users')).toBe(false)
    expect(can(null, 'create_connections')).toBe(false)
  })
})

describe('groupLevel', () => {
  const data = [
    grant({ access: 'read' }),
    grant({ schema: 'public', access: 'write' }),
    grant({ schema: 'public', table: 'secret', access: 'none' }),
    grant({ group: 'g2', access: 'ddl' }),
  ]
  const at = (schema: string | null, table: string | null) => ({ connection: 'c1', database: null, schema, table })

  it('lets the most specific grant of the group win', () => {
    expect(groupLevel(data, 'g1', at('public', 'orders'))).toBe('write')
    expect(groupLevel(data, 'g1', at('public', 'SECRET'))).toBe('none')
    expect(groupLevel(data, 'g1', at('other', 'x'))).toBe('read')
    expect(groupLevel(data, 'g3', at('public', 'orders'))).toBe('none')
  })

  it('gives what a scope inherits from the grants above it', () => {
    expect(inheritedLevel(data, 'g1', at('public', 'secret'))).toBe('write')
    expect(inheritedLevel(data, 'g1', at('public', null))).toBe('read')
    expect(ownGrant(data, 'g1', at('public', 'secret'))?.access).toBe('none')
    expect(ownGrant(data, 'g1', at('public', 'orders'))).toBeUndefined()
  })

  it('matches database-scoped grants only in their database', () => {
    const scoped = [grant({ database: 'sales', access: 'read' })]
    expect(groupLevel(scoped, 'g1', { connection: 'c1', database: 'sales', schema: null, table: 't' })).toBe('read')
    expect(groupLevel(scoped, 'g1', { connection: 'c1', database: 'hr', schema: null, table: 't' })).toBe('none')
  })
})

describe('tableScope', () => {
  it('names tables as the server does', () => {
    expect(tableScope('postgresql', { name: 'orders' })).toEqual({ schema: 'public', table: 'orders' })
    expect(tableScope('postgresql', { name: 'sales.orders', schema: 'sales' })).toEqual({ schema: 'sales', table: 'orders' })
    expect(tableScope('mssql', { name: 'hr.people' })).toEqual({ schema: 'hr', table: 'people' })
    expect(tableScope('sqlite', { name: 'orders' })).toEqual({ schema: null, table: 'orders' })
  })
})
