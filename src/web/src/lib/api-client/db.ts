// `dblumi.db` of the API scripts, parent side: the sandbox asks for a query over postMessage, it runs here
// through the query API of the SQL editor (same RBAC, same guardrails — never confirmed for the script).

import { readSSE } from '@/api/client'
import { connectionsApi, type Connection, type DbDriver } from '@/api/connections'
import { isMongo, isRedis, sqlString } from '@/lib/query-dialect'
import { quoteRedisArg } from '@/lib/redis-command'

export type ScriptDbQuery = {
  /** A connection name (case-insensitive) or id. */
  connection: string
  sql: string
  params: unknown[]
  database: string | null
}

export type ScriptDbResult = {
  rows: Record<string, unknown>[]
  columns: string[]
  rowCount: number
  /** More rows than {@link SCRIPT_DB_MAX_ROWS}: only the first ones are returned. */
  truncated: boolean
}

export type ScriptDbHandler = (query: ScriptDbQuery, signal: AbortSignal) => Promise<ScriptDbResult>

export const SCRIPT_DB_MAX_ROWS = 1000

/** The connection a script names, by id or by name (case-insensitive). */
export function findScriptConnection(connections: Connection[], ref: string): Connection {
  const wanted = ref.trim()
  const byId = connections.find((c) => c.id === wanted)
  if (byId) return byId
  const byName = connections.filter((c) => c.name.trim().toLowerCase() === wanted.toLowerCase())
  if (byName.length > 1) throw new Error(`Plusieurs connexions s'appellent « ${wanted} » : utilisez son identifiant.`)
  if (byName.length === 0) throw new Error(`Connexion « ${wanted} » introuvable ou non autorisée.`)
  return byName[0]!
}

function sqlParam(driver: DbDriver, value: unknown): string {
  if (value === null || value === undefined) return 'NULL'
  if (typeof value === 'number') {
    if (!Number.isFinite(value)) throw new Error(`Paramètre invalide : ${value}`)
    return String(value)
  }
  if (typeof value === 'bigint') return String(value)
  if (typeof value === 'boolean') {
    if (driver === 'mssql' || driver === 'oracle') return value ? '1' : '0'
    return value ? 'TRUE' : 'FALSE'
  }
  if (value instanceof Date) return sqlString(driver, value.toISOString())
  if (typeof value === 'object') return sqlString(driver, JSON.stringify(value))
  return sqlString(driver, String(value))
}

function mongoParam(value: unknown): string {
  if (value === undefined) return 'null'
  if (typeof value === 'number' && !Number.isFinite(value)) throw new Error(`Paramètre invalide : ${value}`)
  if (typeof value === 'bigint') return String(value)
  return JSON.stringify(value instanceof Date ? value.toISOString() : value)
}

function redisParam(value: unknown): string {
  if (value === null || value === undefined) return '""'
  return quoteRedisArg(typeof value === 'object' ? JSON.stringify(value) : String(value))
}

/**
 * Replaces the `$1`, `$2`… placeholders by the parameters, as literals of the connection's language
 * (the query API takes no parameters). Placeholders inside strings, quoted identifiers and comments are
 * left alone, as are PostgreSQL's `$$` / `$tag$` quotes.
 */
export function bindScriptParams(driver: DbDriver, sql: string, params: unknown[]): string {
  if (params.length === 0) return sql
  const literal = isMongo(driver) ? mongoParam : isRedis(driver) ? redisParam : (v: unknown) => sqlParam(driver, v)
  const used = new Set<number>()
  let out = ''
  let i = 0
  while (i < sql.length) {
    const c = sql[i]!
    const next = sql[i + 1]
    // Strings and quoted identifiers ('…', "…", `…`), kept as they are.
    if (c === "'" || c === '"' || c === '`') {
      let j = i + 1
      while (j < sql.length) {
        if (sql[j] === '\\' && (driver === 'mysql' || isMongo(driver) || isRedis(driver))) { j += 2; continue }
        if (sql[j] === c) {
          if (sql[j + 1] === c) { j += 2; continue }
          break
        }
        j++
      }
      out += sql.slice(i, j + 1)
      i = j + 1
      continue
    }
    if ((c === '-' && next === '-' && !isMongo(driver)) || (c === '/' && next === '/' && isMongo(driver)) || (c === '#' && driver === 'mysql')) {
      const end = sql.indexOf('\n', i)
      const j = end < 0 ? sql.length : end
      out += sql.slice(i, j)
      i = j
      continue
    }
    if (c === '/' && next === '*') {
      const end = sql.indexOf('*/', i + 2)
      const j = end < 0 ? sql.length : end + 2
      out += sql.slice(i, j)
      i = j
      continue
    }
    if (c === '$') {
      const num = /^\$(\d+)/.exec(sql.slice(i))
      if (num && !/[\w$]/.test(sql[i - 1] ?? '')) {
        const n = Number(num[1])
        if (n < 1 || n > params.length) throw new Error(`Paramètre $${n} absent (${params.length} fourni${params.length > 1 ? 's' : ''}).`)
        used.add(n)
        out += literal(params[n - 1])
        i += num[0].length
        continue
      }
      const tag = driver === 'postgresql' ? /^\$([A-Za-z_][\w]*)?\$/.exec(sql.slice(i)) : null
      if (tag) {
        const end = sql.indexOf(tag[0], i + tag[0].length)
        const j = end < 0 ? sql.length : end + tag[0].length
        out += sql.slice(i, j)
        i = j
        continue
      }
    }
    out += c
    i++
  }
  if (used.size < params.length) {
    const missing = params.map((_, k) => k + 1).filter((n) => !used.has(n))
    throw new Error(`Paramètre${missing.length > 1 ? 's' : ''} inutilisé${missing.length > 1 ? 's' : ''} : ${missing.map((n) => `$${n}`).join(', ')} (utilisez $1, $2… dans la requête).`)
  }
  return out
}

/** The answer of the query API, read like the SQL editor reads it, a guardrail being an error. */
export async function readScriptQuery(
  stream: AsyncIterable<{ event: string; data: unknown }>,
  maxRows = SCRIPT_DB_MAX_ROWS,
): Promise<ScriptDbResult> {
  let columns: string[] = []
  const rows: Record<string, unknown>[] = []
  let truncated = false
  let done: { rowCount?: number } | null = null
  for await (const { event, data } of stream) {
    if (event === '__http') {
      const { status, body } = data as { status: number; body: Record<string, unknown> }
      if (status === 422 && body['type'] === 'guardrail') {
        throw new Error(`Requête bloquée par les garde-fous de la connexion (confirmation impossible depuis un script) : ${String(body['message'] ?? '')}`)
      }
      throw new Error(String(body['message'] ?? body['title'] ?? `Erreur ${status}`))
    }
    if (event === 'columns') {
      columns = Array.isArray(data) ? data.map((c) => String((c as { name?: unknown })?.name ?? c)) : []
    } else if (event === 'rows') {
      for (const row of Array.isArray(data) ? (data as Record<string, unknown>[]) : []) {
        if (rows.length < maxRows) rows.push(row)
        else truncated = true
      }
    } else if (event === 'done') {
      done = data as { rowCount?: number }
    } else if (event === 'error') {
      const d = data as { message?: string; detail?: string }
      throw new Error([d.message || 'Échec de la requête', d.detail].filter(Boolean).join('\n'))
    }
  }
  if (!done) throw new Error('La connexion au serveur a été interrompue.')
  const rowCount = typeof done.rowCount === 'number' ? done.rowCount : rows.length
  return { rows, columns, rowCount: truncated ? rows.length : rowCount, truncated }
}

/** The default handler: resolves the connection, binds the parameters, runs the statement without forcing. */
export const runScriptDbQuery: ScriptDbHandler = async (query, signal) => {
  const { connections } = await connectionsApi.list()
  const conn = findScriptConnection(connections, query.connection)
  if (conn.driver === 'http') throw new Error(`« ${conn.name} » n'est pas une base de données.`)
  const sql = bindScriptParams(conn.driver, query.sql, query.params)
  if (!sql.trim()) throw new Error('Requête vide.')
  const body = { connectionId: conn.id, database: query.database ?? undefined, sql, limit: SCRIPT_DB_MAX_ROWS + 1, force: false, source: 'action' }
  return readScriptQuery(readSSE('/query', body, signal))
}
