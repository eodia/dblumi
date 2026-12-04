import { create } from 'zustand'
import { ApiError } from '@/api/client'
import { planApi, type Plan } from '@/api/plan'
import { useEditorStore } from '@/stores/editor.store'
import { explainTarget } from '@/lib/plan'

export type PlanEntry = {
  status: 'running' | 'done' | 'error'
  sql: string
  analyze: boolean
  plan: Plan | null
  error: string | null
}

type PlanState = {
  /** Open plan view per editor tab. */
  byTab: Record<string, PlanEntry>
  /** Explains the selection (or first statement) of the active tab and opens its plan view. */
  explainActive: (options?: { analyze?: boolean; sql?: string }) => Promise<void>
  close: (tabId: string) => void
}

let runSeq = 0

export const usePlanStore = create<PlanState>()((set, get) => ({
  byTab: {},

  explainActive: async ({ analyze = false, sql: given } = {}) => {
    const editor = useEditorStore.getState()
    const { activeConnectionId, activeDatabase, activeTabId, connectionDrivers, selection } = editor
    const tab = editor.tabs.find((t) => t.id === activeTabId)
    if (!activeConnectionId || !tab) return
    const sql = given ?? explainTarget(connectionDrivers[activeConnectionId], tab.sql, selection)
    if (!sql) return

    const seq = ++runSeq
    const put = (entry: PlanEntry) => set({ byTab: { ...get().byTab, [activeTabId]: entry } })
    put({ status: 'running', sql, analyze, plan: null, error: null })
    try {
      // The ANALYZE confirmation is asked by the UI before calling: `force` skips the guardrail.
      const plan = await planApi.explain({
        connectionId: activeConnectionId,
        database: activeDatabase ?? undefined,
        sql,
        analyze,
        force: analyze,
      })
      if (seq === runSeq && get().byTab[activeTabId]) put({ status: 'done', sql, analyze, plan, error: null })
    } catch (err) {
      if (seq !== runSeq || !get().byTab[activeTabId]) return
      const body = err instanceof ApiError ? (err.body as { message?: string; detail?: string } | undefined) : undefined
      const message = body?.detail ? `${body.message ?? err}: ${body.detail}` : err instanceof Error ? err.message : String(err)
      put({ status: 'error', sql, analyze, plan: null, error: message })
    }
  },

  close: (tabId) => {
    if (!get().byTab[tabId]) return
    const { [tabId]: _closed, ...rest } = get().byTab
    set({ byTab: rest })
  },
}))
