import { create } from 'zustand'
import { persist } from 'zustand/middleware'
import { pushFilterHistory, type FilterHistoryEntry } from '@/lib/table-filters'

/** Filters applied on each table (key: filterHistoryKey), most recent first, in this browser only. */
type FilterHistoryState = { byTable: Record<string, FilterHistoryEntry[]> }

export const useFilterHistoryStore = create<FilterHistoryState>()(
  persist(() => ({ byTable: {} as Record<string, FilterHistoryEntry[]> }), { name: 'dblumi-filter-history', version: 1 }),
)

export function recordFilterHistory(key: string, entry: FilterHistoryEntry) {
  useFilterHistoryStore.setState((s) => ({ byTable: { ...s.byTable, [key]: pushFilterHistory(s.byTable[key] ?? [], entry) } }))
}

export function removeFilterHistory(key: string, at: number) {
  useFilterHistoryStore.setState((s) => ({ byTable: { ...s.byTable, [key]: (s.byTable[key] ?? []).filter((e) => e.at !== at) } }))
}

export function clearFilterHistory(key: string) {
  useFilterHistoryStore.setState((s) => {
    const { [key]: _, ...rest } = s.byTable
    return { byTable: rest }
  })
}
