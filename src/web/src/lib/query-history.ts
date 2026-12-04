import type { HistoryEntry, LegacyHistoryEntry } from '@/api/history'

/** Where the browser kept the history before the server recorded it. */
export const LEGACY_HISTORY_KEY = 'dblumi:qhistory'
/** What one import sends at most (the server accepts 500). */
export const LEGACY_IMPORT_MAX = 500

/** The valid entries of the former localStorage history (best effort: junk is dropped). */
export function parseLegacyHistory(raw: string | null): LegacyHistoryEntry[] {
  if (!raw) return []
  let data: unknown
  try { data = JSON.parse(raw) } catch { return [] }
  if (!Array.isArray(data)) return []
  const out: LegacyHistoryEntry[] = []
  for (const item of data) {
    if (!item || typeof item !== 'object') continue
    const e = item as Record<string, unknown>
    const sql = typeof e['sql'] === 'string' ? e['sql'].trim() : ''
    const executedAt = typeof e['executedAt'] === 'string' ? e['executedAt'] : ''
    if (!sql || Number.isNaN(Date.parse(executedAt))) continue
    const entry: LegacyHistoryEntry = { sql, executedAt: new Date(executedAt).toISOString() }
    if (typeof e['connectionId'] === 'string' && e['connectionId']) entry.connectionId = e['connectionId']
    if (typeof e['durationMs'] === 'number' && Number.isFinite(e['durationMs']) && e['durationMs'] >= 0) entry.durationMs = e['durationMs']
    out.push(entry)
    if (out.length >= LEGACY_IMPORT_MAX) break
  }
  return out
}

let migration: Promise<void> | null = null

/**
 * Sends the former localStorage history to the server once, then forgets it.
 * The key is kept when the import fails, to retry on the next load.
 */
export function migrateLegacyHistory(
  importEntries: (entries: LegacyHistoryEntry[]) => Promise<unknown>,
  storage: Pick<Storage, 'getItem' | 'removeItem'> | undefined = globalThis.localStorage,
): Promise<void> {
  if (migration) return migration
  migration = (async () => {
    let raw: string | null = null
    try { raw = storage?.getItem(LEGACY_HISTORY_KEY) ?? null } catch { return }
    if (raw === null) return
    const entries = parseLegacyHistory(raw)
    try {
      if (entries.length > 0) await importEntries(entries)
      storage?.removeItem(LEGACY_HISTORY_KEY)
    } catch {
      migration = null
    }
  })()
  return migration
}

/** For tests: lets `migrateLegacyHistory` run again. */
export function resetLegacyMigration() {
  migration = null
}

/** The first lines of a statement, for a compact preview. */
export function sqlPreview(sql: string, maxLines = 4, maxChars = 400): string {
  const lines = sql.trim().split('\n')
  let preview = lines.slice(0, maxLines).join('\n')
  if (preview.length > maxChars) preview = preview.slice(0, maxChars)
  return preview.length < sql.trim().length ? `${preview}…` : preview
}

/** Where an entry can be reopened: its connection, on its database when not the connection's own. */
export function historyTarget(
  entry: Pick<HistoryEntry, 'connectionId' | 'database'>,
  connectionDatabase: string | null | undefined,
): { connectionId: string; database: string | null } | null {
  if (!entry.connectionId) return null
  const database = entry.database && entry.database !== (connectionDatabase ?? null) ? entry.database : null
  return { connectionId: entry.connectionId, database }
}
