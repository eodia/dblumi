import type { User } from '@/api/auth'
import type { DbDriver, SchemaTable } from '@/api/connections'
import { ACCESS_LEVELS, type AccessLevel, type DataGrant, type Right } from '@/api/permissions'
import { useAuthStore } from '@/stores/auth.store'

/** Whether the user holds an admin right (administrators hold them all). */
export function can(user: Pick<User, 'isAdmin' | 'rights'> | null | undefined, right: Right): boolean {
  return !!user && (user.isAdmin || (user.rights ?? []).includes(right))
}

export function useCan(right: Right): boolean {
  return useAuthStore((s) => can(s.user, right))
}

/** Owner, administrator or `manage_connections` holder: may edit, delete and share. */
export function canManageConnection(
  user: Pick<User, 'id' | 'isAdmin' | 'rights'> | null | undefined,
  conn: { createdBy: string },
): boolean {
  return !!user && (conn.createdBy === user.id || can(user, 'manage_connections'))
}

export const accessRank = (a: AccessLevel) => ACCESS_LEVELS.indexOf(a)

/** Which parts of the administration the user may open. */
export type AdminAccess = {
  users: boolean
  connections: boolean
  permissions: boolean
  any: boolean
}

/** Owning a connection opens nothing here: its sharing is set from the connection itself. */
export function adminAccessOf(user: Pick<User, 'isAdmin' | 'rights'> | null | undefined): AdminAccess {
  const users = can(user, 'manage_users')
  const connections = can(user, 'manage_connections')
  const permissions = can(user, 'manage_permissions')
  return { users, connections, permissions, any: users || connections || permissions }
}

/** Drivers whose permissions know only the whole connection. */
export const isSqlDriver = (driver: DbDriver) => driver !== 'mongodb' && driver !== 'redis' && driver !== 'http'

/** Drivers whose server holds several databases, each with grants of its own. */
export const hasDatabases = (driver: DbDriver) =>
  driver === 'postgresql' || driver === 'mysql' || driver === 'mssql'

function defaultSchema(driver: DbDriver): string | null {
  if (driver === 'postgresql') return 'public'
  if (driver === 'mssql') return 'dbo'
  return null
}

/** `(schema, table)` of a schema table, as the permissions name them (mirrors the server's guard). */
export function tableScope(driver: DbDriver, table: Pick<SchemaTable, 'name' | 'schema'>): { schema: string | null; table: string } {
  if (table.schema) {
    const prefix = `${table.schema}.`
    return { schema: table.schema, table: table.name.startsWith(prefix) ? table.name.slice(prefix.length) : table.name }
  }
  if (['postgresql', 'mssql', 'trino', 'snowflake'].includes(driver)) {
    const dot = table.name.indexOf('.')
    if (dot > 0) return { schema: table.name.slice(0, dot), table: table.name.slice(dot + 1) }
  }
  return { schema: defaultSchema(driver), table: table.name }
}

const same = (a: string, b: string) => a.toLowerCase() === b.toLowerCase()
const part = (v: string | null | undefined) => v ?? ''

export type Target = { connection: string; database: string | null; schema: string | null; table: string | null }

function specificity(g: Target) {
  return (g.table ? 4 : 0) + (g.schema ? 2 : 0) + (g.database ? 1 : 0)
}

/** The grant set exactly at this scope, if any. */
export function ownGrant(data: readonly DataGrant[], group: string, at: Target): DataGrant | undefined {
  return data.find(
    (g) =>
      g.group === group &&
      g.connection === at.connection &&
      same(part(g.database), part(at.database)) &&
      same(part(g.schema), part(at.schema)) &&
      same(part(g.table), part(at.table)),
  )
}

/**
 * The level a group gets at a scope: the most specific of its grants that
 * covers it, as the server resolves it. `exclude` leaves out the grant set at
 * that very scope, which gives what it inherits.
 */
export function groupLevel(data: readonly DataGrant[], group: string, at: Target, exclude = false): AccessLevel {
  const covers = (want: string | null, have: string | null) => !want || (!!have && same(want, have))
  let best: DataGrant | undefined
  for (const g of data) {
    if (g.group !== group || g.connection !== at.connection) continue
    if (!covers(g.database, at.database) || !covers(g.schema, at.schema)) continue
    if (g.table && !(at.table && same(g.table, at.table))) continue
    if (exclude && specificity(g) === specificity(at)) continue
    if (
      !best ||
      specificity(g) > specificity(best) ||
      (specificity(g) === specificity(best) && accessRank(g.access) > accessRank(best.access))
    ) {
      best = g
    }
  }
  return best?.access ?? 'none'
}

/** The level a group inherits at a scope from the grants above it. */
export function inheritedLevel(data: readonly DataGrant[], group: string, at: Target): AccessLevel {
  return groupLevel(data, group, at, true)
}
