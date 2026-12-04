import { api } from './client'

/** One server session, normalized across drivers (`GET /connections/:id/activity`). */
export type ActivitySession = {
  /** pid (PostgreSQL), thread id (MySQL), spid (SQL Server), `sid,serial#` (Oracle). */
  id: string
  user: string | null
  database: string | null
  application: string | null
  client: string | null
  state: string | null
  wait: string | null
  startedAt: string | null
  queryStartedAt: string | null
  durationMs: number | null
  query: string | null
  blockedBy: string[]
  active: boolean
}

export type LockWait = {
  blockedId: string
  blockingId: string
  lockType: string | null
  mode: string | null
  object: string | null
  waitMs: number | null
}

export type ServerActivity = {
  supported: boolean
  canCancel: boolean
  canKill: boolean
  sessions: ActivitySession[]
  locks: LockWait[]
  locksError: string | null
}

const dbQuery = (database?: string | null) => (database ? `?database=${encodeURIComponent(database)}` : '')

export const activityApi = {
  get: (connectionId: string, database?: string | null) =>
    api.get<ServerActivity>(`/connections/${connectionId}/activity${dbQuery(database)}`),
  cancel: (connectionId: string, sessionId: string, database?: string | null) =>
    api.post<void>(`/connections/${connectionId}/activity/${encodeURIComponent(sessionId)}/cancel${dbQuery(database)}`),
  kill: (connectionId: string, sessionId: string, database?: string | null) =>
    api.post<void>(`/connections/${connectionId}/activity/${encodeURIComponent(sessionId)}/kill${dbQuery(database)}`),
}

/** `1 h 02 min`, `3 min 05 s`, `4,2 s`, `120 ms`. */
export function formatDuration(ms: number | null | undefined): string {
  if (ms == null || !Number.isFinite(ms)) return '—'
  if (ms < 1000) return `${Math.round(ms)} ms`
  const s = ms / 1000
  if (s < 60) return `${s < 10 ? s.toFixed(1) : Math.round(s)} s`
  const total = Math.floor(s)
  const h = Math.floor(total / 3600)
  const m = Math.floor((total % 3600) / 60)
  const sec = total % 60
  return h > 0 ? `${h} h ${String(m).padStart(2, '0')} min` : `${m} min ${String(sec).padStart(2, '0')} s`
}

/**
 * The lock waits as chains, from the root blocker down: `[[root, waiter, waiter-of-waiter], …]`.
 * A session blocked by several others appears under each of them; cycles (deadlocks) stop.
 */
export function blockingChains(locks: Pick<LockWait, 'blockedId' | 'blockingId'>[]): string[][] {
  const waiters = new Map<string, string[]>()
  const blocked = new Set<string>()
  for (const l of locks) {
    if (l.blockedId === l.blockingId) continue
    const list = waiters.get(l.blockingId) ?? []
    if (!list.includes(l.blockedId)) list.push(l.blockedId)
    waiters.set(l.blockingId, list)
    blocked.add(l.blockedId)
  }
  let roots = [...waiters.keys()].filter((id) => !blocked.has(id))
  // Only cycles: start anywhere.
  if (roots.length === 0 && waiters.size > 0) roots = [[...waiters.keys()].sort()[0]!]
  const chains: string[][] = []
  const walk = (path: string[]) => {
    const next = (waiters.get(path[path.length - 1]!) ?? []).filter((id) => !path.includes(id))
    if (next.length === 0) {
      if (path.length > 1) chains.push(path)
      return
    }
    for (const id of next) walk([...path, id])
  }
  for (const r of roots) walk([r])
  return chains
}
