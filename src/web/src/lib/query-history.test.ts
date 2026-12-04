import { beforeEach, describe, expect, it, vi } from 'vitest'
import {
  LEGACY_HISTORY_KEY,
  LEGACY_IMPORT_MAX,
  historyTarget,
  migrateLegacyHistory,
  parseLegacyHistory,
  resetLegacyMigration,
  sqlPreview,
} from './query-history'
import { historyQueryString } from '@/api/history'

function memoryStorage(initial: Record<string, string> = {}) {
  const data = new Map(Object.entries(initial))
  return {
    getItem: (k: string) => data.get(k) ?? null,
    removeItem: (k: string) => { data.delete(k) },
    has: (k: string) => data.has(k),
  }
}

describe('parseLegacyHistory', () => {
  it('keeps valid entries and drops junk', () => {
    const raw = JSON.stringify([
      { sql: ' SELECT 1 ', connectionId: 'c1', executedAt: '2026-01-02T03:04:05.000Z', durationMs: 12 },
      { sql: '', executedAt: '2026-01-02T03:04:05.000Z' },
      { sql: 'SELECT 2', executedAt: 'not a date' },
      { sql: 'SELECT 3', executedAt: '2026-01-02T03:04:05Z', durationMs: -1 },
      null,
      42,
    ])
    expect(parseLegacyHistory(raw)).toEqual([
      { sql: 'SELECT 1', connectionId: 'c1', executedAt: '2026-01-02T03:04:05.000Z', durationMs: 12 },
      { sql: 'SELECT 3', executedAt: '2026-01-02T03:04:05.000Z' },
    ])
  })

  it('survives broken or missing data and bounds the size', () => {
    expect(parseLegacyHistory(null)).toEqual([])
    expect(parseLegacyHistory('{oops')).toEqual([])
    expect(parseLegacyHistory('{"sql":"x"}')).toEqual([])
    const many = Array.from({ length: LEGACY_IMPORT_MAX + 10 }, (_, i) => ({ sql: `SELECT ${i}`, executedAt: '2026-01-01T00:00:00Z' }))
    expect(parseLegacyHistory(JSON.stringify(many))).toHaveLength(LEGACY_IMPORT_MAX)
  })
})

describe('migrateLegacyHistory', () => {
  beforeEach(() => resetLegacyMigration())

  it('imports once, then removes the key', async () => {
    const storage = memoryStorage({ [LEGACY_HISTORY_KEY]: JSON.stringify([{ sql: 'SELECT 1', executedAt: '2026-01-01T00:00:00Z' }]) })
    const importer = vi.fn().mockResolvedValue({ imported: 1 })
    await migrateLegacyHistory(importer, storage)
    await migrateLegacyHistory(importer, storage)
    expect(importer).toHaveBeenCalledTimes(1)
    expect(importer.mock.calls[0]![0]).toEqual([{ sql: 'SELECT 1', executedAt: '2026-01-01T00:00:00.000Z' }])
    expect(storage.has(LEGACY_HISTORY_KEY)).toBe(false)
  })

  it('keeps the key to retry when the import fails', async () => {
    const storage = memoryStorage({ [LEGACY_HISTORY_KEY]: JSON.stringify([{ sql: 'SELECT 1', executedAt: '2026-01-01T00:00:00Z' }]) })
    const importer = vi.fn().mockRejectedValueOnce(new Error('offline')).mockResolvedValue({ imported: 1 })
    await migrateLegacyHistory(importer, storage)
    expect(storage.has(LEGACY_HISTORY_KEY)).toBe(true)
    await migrateLegacyHistory(importer, storage)
    expect(importer).toHaveBeenCalledTimes(2)
    expect(storage.has(LEGACY_HISTORY_KEY)).toBe(false)
  })

  it('does nothing without legacy data, and drops an unreadable key without calling the server', async () => {
    const importer = vi.fn()
    await migrateLegacyHistory(importer, memoryStorage())
    resetLegacyMigration()
    const storage = memoryStorage({ [LEGACY_HISTORY_KEY]: 'garbage' })
    await migrateLegacyHistory(importer, storage)
    expect(importer).not.toHaveBeenCalled()
    expect(storage.has(LEGACY_HISTORY_KEY)).toBe(false)
  })
})

describe('helpers', () => {
  it('builds the list query string', () => {
    expect(historyQueryString({})).toBe('')
    expect(historyQueryString({ connectionId: 'c', q: ' a b ', status: 'error', limit: 20 }, '2026|x')).toBe(
      '?connectionId=c&q=a+b&status=error&limit=20&before=2026%7Cx',
    )
  })

  it('previews long statements', () => {
    expect(sqlPreview('SELECT 1')).toBe('SELECT 1')
    expect(sqlPreview('a\nb\nc', 2)).toBe('a\nb…')
    expect(sqlPreview('x'.repeat(500), 4, 10)).toBe(`${'x'.repeat(10)}…`)
  })

  it('reopens on the database only when it is not the connection own one', () => {
    expect(historyTarget({ connectionId: null, database: 'db' }, null)).toBeNull()
    expect(historyTarget({ connectionId: 'c', database: 'main' }, 'main')).toEqual({ connectionId: 'c', database: null })
    expect(historyTarget({ connectionId: 'c', database: 'other' }, 'main')).toEqual({ connectionId: 'c', database: 'other' })
  })
})
