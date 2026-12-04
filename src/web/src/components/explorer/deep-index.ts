import { useEffect, useMemo, useRef, useSyncExternalStore } from 'react'
import { useQuery, useQueryClient, type QueryClient } from '@tanstack/react-query'
import { connectionsApi, schemaQuery, type Connection, type DbSchema } from '@/api/connections'
import { apiCollectionsQuery } from '@/api/api-client'
import { connectionFoldersQuery, type ConnectionFolder } from '@/api/connection-folders'
import { savedQueriesApi, type SavedQuery } from '@/api/saved-queries'
import { collectionQuery } from '@/components/api/api.store'
import type { CollectionDetail } from '@/lib/api-client/types'
import { fold } from '@/lib/search'

/**
 * Drivers whose databases the explorer lists under the connection. Oracle lists
 * users and SQLite is one file: no such level. Trino and Snowflake list catalogs
 * only when the connection does not pin one (otherwise they list its schemas).
 */
export function hasDatabaseLevel(conn: Connection): boolean {
  switch (conn.driver) {
    case 'postgresql':
    case 'mysql':
    case 'mssql':
    case 'mongodb':
    case 'redis':
      return true
    case 'trino':
    case 'snowflake':
      return !conn.database
    default:
      return false
  }
}

export const databasesQuery = (id: string) => ({
  queryKey: ['databases', id] as const,
  queryFn: () => connectionsApi.databases(id),
  staleTime: 60_000,
})

/** The connection's databases, its own first. */
export function sortDatabases(list: readonly string[], pinned: string | null): string[] {
  return [...list].sort((a, b) => (a === pinned ? -1 : b === pinned ? 1 : a.localeCompare(b)))
}

// ── Warming: what a deep search reads beyond what the explorer shows ────────────

/** At most this many databases read per connection, and schemas in all. */
const DATABASES_PER_CONNECTION = 30
const MAX_SCHEMAS = 120
const WORKERS = 4
const SCHEMA_FRESH = 5 * 60_000
const REWARM_AFTER = 60_000

let warming: Promise<void> | null = null
let warmedAt = 0
const listeners = new Set<() => void>()
const notify = () => { for (const l of listeners) l() }

/** Whether the deep index is being read — the explorer and the palette say so. */
export function useWarming(): boolean {
  return useSyncExternalStore((cb) => { listeners.add(cb); return () => { listeners.delete(cb) } }, () => warming !== null)
}

async function pool(jobs: Array<() => Promise<unknown>>) {
  const queue = [...jobs]
  const worker = async () => {
    for (let job = queue.shift(); job; job = queue.shift()) await job().catch(() => undefined)
  }
  await Promise.all(Array.from({ length: WORKERS }, worker))
}

/**
 * Reads, a few at a time, the databases of every connection, their schemas (cached by the
 * server) and the API collections: what is already fresh is not asked again. A connection
 * that cannot be reached is simply not searched.
 */
export function warmDeepIndex(qc: QueryClient, conns: readonly Connection[]): Promise<void> {
  if (warming) return warming
  if (Date.now() - warmedAt < REWARM_AFTER) return Promise.resolve()
  const run = async () => {
    const schemas: Array<[string, string | null]> = []
    await pool(conns.map((c) => async () => {
      if (c.driver === 'http') {
        await qc.fetchQuery({ ...collectionQuery(c.id), staleTime: 60_000 })
      } else if (hasDatabaseLevel(c)) {
        try {
          const { databases } = await qc.fetchQuery(databasesQuery(c.id))
          for (const db of sortDatabases(databases, c.database).slice(0, DATABASES_PER_CONNECTION)) schemas.push([c.id, db])
        } catch {
          // Without the right to list databases, the explorer browses the connection's own.
          schemas.push([c.id, null])
        }
      } else {
        schemas.push([c.id, null])
      }
    }))
    await pool(schemas.slice(0, MAX_SCHEMAS).map(([id, db]) => () => qc.fetchQuery({ ...schemaQuery(id, db), staleTime: SCHEMA_FRESH, retry: false })))
  }
  warming = run().finally(() => {
    warming = null
    warmedAt = Date.now()
    notify()
  })
  notify()
  return warming
}

// ── The catalog: everything searchable, read from the query cache ─────────────

export type SchemaEntry = { conn: Connection; database: string | null; schema: DbSchema }

export type DeepCatalog = {
  /** Database connections and API collections. */
  connections: Connection[]
  folders: ConnectionFolder[]
  /** Connection → its folder. */
  folderOf: Record<string, string>
  databases: Map<string, string[]>
  schemas: SchemaEntry[]
  collections: Map<string, CollectionDetail>
  savedQueries: SavedQuery[]
}

const SEARCHED = new Set(['schema', 'databases', 'api-collection'])

/** Moves when a schema, a database list or a collection arrives. */
function useCacheVersion(qc: QueryClient): number {
  const version = useRef(0)
  return useSyncExternalStore(
    (cb) => qc.getQueryCache().subscribe((e) => {
      if (!SEARCHED.has(String(e.query.queryKey[0]))) return
      if (e.type === 'removed' || (e.type === 'updated' && e.action.type === 'success')) {
        version.current++
        cb()
      }
    }),
    () => version.current,
  )
}

/**
 * Everything a deep search goes through. `active`: the search is on — the databases,
 * schemas and collections not read yet are read.
 */
export function useDeepCatalog(active: boolean): DeepCatalog {
  const qc = useQueryClient()
  const { data: dbData } = useQuery({ queryKey: ['connections'], queryFn: connectionsApi.list })
  const { data: apiData } = useQuery(apiCollectionsQuery)
  const { data: folderData } = useQuery(connectionFoldersQuery)
  const { data: savedData } = useQuery({ queryKey: ['saved-queries'], queryFn: savedQueriesApi.list, staleTime: 60_000 })
  const connections = useMemo(() => [...(dbData?.connections ?? []), ...(apiData ?? [])], [dbData, apiData])
  const version = useCacheVersion(qc)

  useEffect(() => {
    if (active && connections.length > 0) void warmDeepIndex(qc, connections)
  }, [active, connections, qc])

  return useMemo(() => {
    void version
    const byId = new Map(connections.map((c) => [c.id, c]))
    const databases = new Map<string, string[]>()
    for (const [key, data] of qc.getQueriesData<{ databases: string[] }>({ queryKey: ['databases'] })) {
      const conn = byId.get(String(key[1]))
      if (conn && data?.databases) databases.set(conn.id, sortDatabases(data.databases, conn.database))
    }
    const schemas: SchemaEntry[] = []
    for (const [key, data] of qc.getQueriesData<DbSchema>({ queryKey: ['schema'] })) {
      const conn = byId.get(String(key[1]))
      if (conn && data?.tables) schemas.push({ conn, database: (key[2] as string) || null, schema: data })
    }
    const collections = new Map<string, CollectionDetail>()
    for (const [key, data] of qc.getQueriesData<CollectionDetail>({ queryKey: ['api-collection'] })) {
      if (data?.requests && byId.has(String(key[1]))) collections.set(String(key[1]), data)
    }
    return {
      connections,
      folders: folderData?.folders ?? [],
      folderOf: folderData?.items ?? {},
      databases,
      schemas,
      collections,
      savedQueries: savedData?.savedQueries ?? [],
    }
  }, [version, connections, folderData, savedData, qc])
}

// ── The explorer's filter, through all of it ─────────────────────────────────

const SEP = '\u001f'

/** What a filter finds inside the connections, as the explorer's node keys. */
export type DeepHits = {
  /** Connections with something found inside them. */
  connections: Set<string>
  /** `connection␟database` with a table, view, function or column found. */
  databases: Set<string>
  /** Explorer nodes to open to show what was found: `c:…`, `d:…`, `af:…`. */
  open: Set<string>
  /** API requests found, and the folders leading to them. */
  requests: Set<string>
  apiFolders: Set<string>
}

/** `filter`: folded already (see `fold`). */
export function foldedIncludes(filter: string, text: string | null | undefined): boolean {
  return !filter || (!!text && fold(text).includes(filter))
}

export function deepHits(catalog: DeepCatalog, filter: string): DeepHits {
  const hits: DeepHits = { connections: new Set(), databases: new Set(), open: new Set(), requests: new Set(), apiFolders: new Set() }
  if (!filter) return hits
  const has = (text: string | null | undefined) => foldedIncludes(filter, text)
  for (const { conn, database, schema } of catalog.schemas) {
    const found = schema.tables.some((t) => has(t.name) || t.columns.some((c) => has(c.name)))
      || (schema.functions ?? []).some((f) => has(f.name))
    if (!found) continue
    hits.connections.add(conn.id)
    hits.open.add(`c:${conn.id}`)
    if (database !== null && hasDatabaseLevel(conn)) {
      hits.databases.add(`${conn.id}${SEP}${database}`)
      hits.open.add(`d:${conn.id}${SEP}${database}`)
    }
  }
  for (const [connId, dbs] of catalog.databases) {
    if (dbs.some((db) => has(db))) {
      hits.connections.add(connId)
      hits.open.add(`c:${connId}`)
    }
  }
  for (const q of catalog.savedQueries) {
    if (q.connectionId && has(q.name)) {
      hits.connections.add(q.connectionId)
      hits.open.add(`c:${q.connectionId}`)
    }
  }
  for (const [connId, detail] of catalog.collections) {
    const parentOf = new Map(detail.folders.map((f) => [f.id, f.parentId]))
    const lead = (folderId: string | null) => {
      for (let f = folderId; f; f = parentOf.get(f) ?? null) {
        hits.apiFolders.add(f)
        hits.open.add(`af:${f}`)
      }
    }
    let found = false
    for (const r of detail.requests) {
      if (has(r.name) || has(r.spec?.url ?? r.url)) {
        hits.requests.add(r.id)
        lead(r.folderId)
        found = true
      }
    }
    for (const f of detail.folders) {
      if (has(f.name)) {
        lead(f.parentId)
        hits.apiFolders.add(f.id)
        found = true
      }
    }
    if (found) {
      hits.connections.add(connId)
      hits.open.add(`c:${connId}`)
    }
  }
  return hits
}
