import { create } from 'zustand'
import type { DbDriver } from '@/api/connections'

export type QueryBuilderTarget = {
  connectionId: string
  database: string | null
  /** Tables placed on the canvas when it opens. */
  tables: string[]
}

type QueryBuilderState = {
  target: QueryBuilderTarget | null
  /** Bumped on each open so the dialog starts from a fresh model. */
  session: number
  open: (target: QueryBuilderTarget) => void
  close: () => void
}

export const useQueryBuilderStore = create<QueryBuilderState>((set) => ({
  target: null,
  session: 0,
  open: (target) => set((s) => ({ target, session: s.session + 1 })),
  close: () => set({ target: null }),
}))

export function openQueryBuilder(target: { connectionId: string; database?: string | null | undefined; tables?: string[] | undefined }) {
  useQueryBuilderStore.getState().open({ connectionId: target.connectionId, database: target.database ?? null, tables: target.tables ?? [] })
}

/** The builder writes SQL: hidden for document / key-value stores. */
export const supportsQueryBuilder = (driver: DbDriver | undefined): boolean => !!driver && driver !== 'mongodb' && driver !== 'redis'
