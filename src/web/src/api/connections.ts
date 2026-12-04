import { api } from './client'

export type DbDriver = 'postgresql' | 'mysql' | 'oracle' | 'sqlite' | 'trino' | 'mongodb' | 'mssql' | 'snowflake' | 'redis' | 'http'
export type Connection = {
  id: string
  name: string
  driver: DbDriver
  host: string | null
  port: number | null
  database: string | null
  username: string | null
  filePath: string | null
  ssl: boolean
  /** Driver-specific, non-secret settings (Snowflake warehouse and role). */
  options: Record<string, string> | null
  /** A palette name (`blue`…) or, for the older connections, a hex colour. */
  color: string | null
  /** A lucide name, `emoji:…` or `img:…`; the driver's logo when absent. */
  icon: string | null
  environment: string | null
  createdBy: string
  createdAt: string
  updatedAt: string
  /** SSH tunnel; its secrets are never sent back, only whether they are stored. */
  sshEnabled?: boolean
  sshHost?: string | null
  sshPort?: number | null
  sshUser?: string | null
  sshAuth?: SshAuthMethod | null
  sshHasPassword?: boolean
  sshHasKey?: boolean
  sshHasPassphrase?: boolean
  /** The user may only read through it. */
  readOnly?: boolean
}

export type SshAuthMethod = 'password' | 'key'

/** SSH fields of the create/update/test-raw bodies (an empty secret keeps the stored one). */
export type SshInput = {
  sshEnabled?: boolean
  sshHost?: string
  sshPort?: number
  sshUser?: string
  sshAuth?: SshAuthMethod
  sshPassword?: string
  sshPrivateKey?: string
  sshPassphrase?: string
}

export type CreateConnectionInput = {
  name: string
  driver: DbDriver
  host?: string
  port?: number
  database?: string
  username?: string
  password?: string
  filePath?: string
  ssl: boolean
  options?: Record<string, string> | null
  /** `null` clears it (update). */
  color?: string | null
  icon?: string | null
  environment?: string
} & SshInput

export type SchemaTable = {
  /** `schema.table` outside the default schema (PostgreSQL `public`, SQL Server `dbo`). */
  name: string
  type?: 'table' | 'view' | 'materialized_view'
  /** Set by the drivers that browse several schemas (PostgreSQL, SQL Server, Snowflake). */
  schema?: string
  comment?: string
  columns: Array<{
    name: string
    dataType: string
    nullable: boolean
    primaryKey: boolean
  }>
  indexes?: Array<{ name: string; columns: string[]; unique: boolean }>
  foreignKeys?: Array<{ name: string; fields: string[]; referencedDatabase: string; referencedTable: string; referencedFields: string[]; onDelete: string; onUpdate: string }>
}

export type SchemaFunction = {
  name: string
  schema?: string
  kind: 'function' | 'procedure'
  return_type: string
  arguments: string
  language: string
}

export type DbSchema = { tables: SchemaTable[]; functions?: SchemaFunction[] }

/** Detailed structure of one table (structure editor). */
export type TableStructure = {
  schema: string | null
  name: string
  columns: Array<{
    name: string
    dataType: string
    nullable: boolean
    default: string | null
    /** SQL Server: name of the default constraint. */
    defaultConstraint: string | null
    identity: boolean
    primaryKey: boolean
    comment: string | null
  }>
  primaryKey: { name: string | null; columns: string[] } | null
  indexes: Array<{
    name: string
    columns: string[]
    include: string[]
    unique: boolean
    primary: boolean
    constraint: boolean
    method: string | null
    where: string | null
    definition: string | null
    expression: boolean
  }>
  foreignKeys: Array<{
    name: string
    columns: string[]
    referencedSchema: string | null
    referencedTable: string
    referencedColumns: string[]
    onDelete: string | null
    onUpdate: string | null
  }>
  triggers: Array<{
    name: string
    timing: string
    events: string[]
    level: string | null
    enabled: boolean
    definition: string | null
    function: string | null
    functionDefinition: string | null
  }>
}

/** `?database=…` of the routes that browse one database of the server. */
const dbQuery = (database?: string | null) => (database ? `?database=${encodeURIComponent(database)}` : '')

/**
 * React Query options of a schema: the connection's own database, or another
 * one of its server (explorer tabs). Invalidating `['schema', id]` refreshes both.
 */
export const schemaQuery = (connectionId: string | null | undefined, database?: string | null) => ({
  queryKey: ['schema', connectionId ?? '', database ?? ''] as const,
  queryFn: () => connectionsApi.schema(connectionId!, database),
  enabled: !!connectionId,
})

export type TableLook = { database: string | null; table: string; color: string | null; icon: string | null }

/** Colours and pictograms of a connection's tables, shared by all its users. */
export const tableLooksQuery = (connectionId: string | null | undefined) => ({
  queryKey: ['table-looks', connectionId ?? ''] as const,
  queryFn: () => connectionsApi.tableLooks(connectionId!).then((r) => r.looks),
  enabled: !!connectionId,
  staleTime: 60_000,
})

export type DbStats = {
  version: string | null
  encoding: string | null
  timezone: string | null
  sizePretty: string | null
  sizeBytes: number | null
}

export const connectionsApi = {
  list: () => api.get<{ connections: Connection[] }>('/connections'),
  /** Database connections and API collections (`driver: 'http'`) together. */
  listAll: () => api.get<{ connections: Connection[] }>('/connections?kind=all'),
  get: (id: string) => api.get<{ connection: Connection }>(`/connections/${id}`),
  create: (data: CreateConnectionInput) =>
    api.post<{ connection: Connection }>('/connections', data),
  update: (id: string, data: Partial<CreateConnectionInput>) =>
    api.put<{ connection: Connection }>(`/connections/${id}`, data),
  delete: (id: string) => api.del<void>(`/connections/${id}`),
  test: (id: string) =>
    api.post<{ ok: boolean; latencyMs?: number; error?: string }>(`/connections/${id}/test`),
  testRaw: (data: { driver: DbDriver; host?: string; port?: number; database?: string; username?: string; password?: string; filePath?: string; ssl: boolean; options?: Record<string, string> | null } & SshInput) =>
    api.post<{ ok: boolean; latencyMs?: number; error?: string }>('/connections/test-raw', data),
  schema: (id: string, database?: string | null) =>
    api.get<DbSchema>(`/connections/${id}/schema${dbQuery(database)}`),
  getFunction: (id: string, name: string, database?: string | null) =>
    api.get<{ function: SchemaFunction & { source: string; params: Array<{ name: string; type: string }> } }>(`/connections/${id}/function/${encodeURIComponent(name)}${dbQuery(database)}`),
  databases: (id: string) =>
    api.get<{ databases: string[] }>(`/connections/${id}/databases`),
  switchDatabase: (id: string, database: string) =>
    api.post<{ database: string }>(`/connections/${id}/switch-database`, { database }),
  createDatabase: (id: string, name: string) =>
    api.post<{ name: string }>(`/connections/${id}/create-database`, { name }),
  dropDatabase: (id: string, name: string) =>
    api.post<void>(`/connections/${id}/drop-database`, { name }),
  renameDatabase: (id: string, name: string, newName: string) =>
    api.post<{ name: string }>(`/connections/${id}/rename-database`, { name, newName }),
  duplicate: (id: string, name: string) =>
    api.post<{ connection: Connection }>(`/connections/${id}/duplicate`, { name }),
  tableLooks: (id: string) => api.get<{ looks: TableLook[] }>(`/connections/${id}/table-looks`),
  setTableLook: (id: string, look: TableLook) =>
    api.put<{ look: TableLook }>(`/connections/${id}/table-looks`, look),
  stats: (id: string, database?: string | null) => api.get<DbStats>(`/connections/${id}/stats${dbQuery(database)}`),
  tableStructure: (id: string, table: string, opts: { database?: string | null; schema?: string | null } = {}) => {
    const qs = new URLSearchParams()
    if (opts.database) qs.set('database', opts.database)
    if (opts.schema) qs.set('schema', opts.schema)
    const q = qs.toString()
    return api.get<{ structure: TableStructure }>(`/connections/${id}/tables/${encodeURIComponent(table)}/structure${q ? `?${q}` : ''}`)
  },
  getConnectionShares: (id: string) =>
    api.get<{ groups: Array<{ id: string; name: string; color: string | null }>; users: Array<{ id: string; name: string; email: string }> }>(`/connections/${id}/shares`),
  setConnectionShares: (id: string, groupIds: string[], userIds: string[]) =>
    api.put<{ groupIds: string[]; userIds: string[] }>(`/connections/${id}/shares`, { groupIds, userIds }),
  dump: async (id: string, tables: string[], includeData: boolean, database?: string | null) => {
    const res = await fetch(`/api/v1/connections/${id}/dump`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      credentials: 'include',
      body: JSON.stringify({ tables, includeData, database: database || undefined }),
    })
    if (!res.ok) throw new Error('Dump failed')
    return res.text()
  },
}

/** Views and materialized views. */
export function isViewType(type: string | undefined): boolean {
  return type === 'view' || type === 'materialized_view'
}
