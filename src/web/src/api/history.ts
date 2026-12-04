import { api } from './client'
import type { DbDriver } from './connections'

export type HistoryStatus = 'success' | 'error' | 'cancelled'

export type HistoryEntry = {
  id: string
  /** null once the connection is deleted (connectionName is then the last known name). */
  connectionId: string | null
  connectionName: string | null
  driver: DbDriver | null
  database: string | null
  sql: string
  status: HistoryStatus
  error: string | null
  durationMs: number
  rowCount: number | null
  source: string
  executedAt: string
}

export type HistoryPage = { entries: HistoryEntry[]; nextCursor: string | null }

export type HistoryFilters = {
  connectionId?: string | null
  q?: string
  status?: HistoryStatus | null
  limit?: number
}

/** One entry of the former browser-only history (`dblumi:qhistory`). */
export type LegacyHistoryEntry = { sql: string; connectionId?: string; executedAt: string; durationMs?: number }

export function historyQueryString(filters: HistoryFilters, before?: string | null): string {
  const params = new URLSearchParams()
  if (filters.connectionId) params.set('connectionId', filters.connectionId)
  if (filters.q?.trim()) params.set('q', filters.q.trim())
  if (filters.status) params.set('status', filters.status)
  if (filters.limit) params.set('limit', String(filters.limit))
  if (before) params.set('before', before)
  const s = params.toString()
  return s ? `?${s}` : ''
}

export const historyApi = {
  list: (filters: HistoryFilters, before?: string | null) =>
    api.get<HistoryPage>(`/history${historyQueryString(filters, before)}`),
  delete: (id: string) => api.del<void>(`/history/${encodeURIComponent(id)}`),
  clear: (connectionId?: string | null) =>
    api.del<{ deleted: number }>(`/history${connectionId ? `?connectionId=${encodeURIComponent(connectionId)}` : ''}`),
  import: (entries: LegacyHistoryEntry[]) => api.post<{ imported: number }>('/history/import', { entries }),
}

/** The TanStack Query key prefix of every history query. */
export const HISTORY_KEY = ['query-history'] as const
