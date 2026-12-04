import { api } from './client'
import type { DbDriver } from './connections'

export const RIGHTS = [
  'create_connections',
  'manage_connections',
  'manage_users',
  'manage_permissions',
  'generate_data',
] as const
export type Right = (typeof RIGHTS)[number]

/** Rights only an administrator may give or take. */
export const ADMIN_ONLY_RIGHTS: readonly Right[] = ['manage_permissions', 'manage_users']

/** Weakest first. */
export const ACCESS_LEVELS = ['none', 'restricted', 'read', 'write', 'ddl'] as const
export type AccessLevel = (typeof ACCESS_LEVELS)[number]
export type ColumnAccess = 'hidden' | 'masked' | 'read'

export const ROW_OPS = ['eq', 'ne', 'in', 'not_in', 'gt', 'gte', 'lt', 'lte', 'contains', 'empty', 'not_empty'] as const
export type RowOp = (typeof ROW_OPS)[number]
export type RowValue = string | number | boolean
export type RowCondition = { column: string; op: RowOp; values: RowValue[] }

export type GroupKind = 'admin' | 'all' | 'custom'

/** Where a permission applies: `null` parts mean "any". */
export type Scope = {
  connection: string
  database: string | null
  schema: string | null
  table: string | null
}

export type DataGrant = Scope & { group: string; access: AccessLevel }
export type ColumnRule = Scope & { group: string; table: string; column: string; access: ColumnAccess; mask: string | null }
export type RowPolicy = Scope & {
  id: string
  group: string
  table: string
  match: 'all' | 'any'
  conditions: RowCondition[]
  description: string | null
}

export type PermissionGroup = {
  id: string
  name: string
  description: string | null
  color: string | null
  kind: GroupKind
  memberCount: number
}

export type PermissionConnection = { id: string; name: string; driver: DbDriver; isSql: boolean }

export type PermissionsOverview = {
  groups: PermissionGroup[]
  connections: PermissionConnection[]
  rights: Array<{ group: string; right: Right }>
  data: DataGrant[]
  columns: ColumnRule[]
  rows: RowPolicy[]
  attributes: string[]
  rightNames: Right[]
  accessLevels: AccessLevel[]
  rowOperators: RowOp[]
}

export const permissionsKey = ['permissions'] as const

export const permissionsApi = {
  overview: () => api.get<PermissionsOverview>('/permissions'),
  setData: (body: Scope & { group: string; access: AccessLevel | 'inherit' }) =>
    api.put<{ success: true }>('/permissions/data', body),
  setColumn: (body: Scope & { group: string; table: string; column: string; access: ColumnAccess | 'inherit'; mask?: string | null }) =>
    api.put<{ success: true }>('/permissions/column', body),
  setRows: (body: Scope & { group: string; table: string; match: 'all' | 'any'; conditions: RowCondition[]; description: string | null }) =>
    api.put<{ policy: RowPolicy }>('/permissions/rows', body),
  deleteRows: (id: string) => api.del<void>(`/permissions/rows/${id}`),
  setRight: (group: string, right: Right, on: boolean) =>
    api.put<{ success: true }>('/permissions/admin', { group, right, on }),
}
