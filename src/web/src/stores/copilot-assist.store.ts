import { create } from 'zustand'
import type { EditorView } from '@codemirror/view'
import type { DbDriver } from '@/api/connections'
import { streamExplain } from '@/api/copilot'
import { useEditorStore } from '@/stores/editor.store'
import { splitStatementsFor } from '@/lib/query-dialect'
import { fitReplacement, locateExecuted, statementAt } from '@/lib/sql-locate'

/**
 * AI helpers of the SQL editor: "Explain" (streamed into a side panel) and
 * "Fix" (applied back over the statement that failed). The mounted SqlEditor
 * registers its CodeMirror view so the toolbar and the results pane can read
 * the selection and edit the text with undo history.
 */

type ExplainStatus = 'idle' | 'streaming' | 'done' | 'error'

type AssistState = {
  editor: { view: EditorView; driver: DbDriver | undefined } | null
  explainOpen: boolean
  explainSql: string
  explainText: string
  explainStatus: ExplainStatus
  explainError: string | null
  controller: AbortController | null
  registerEditor: (view: EditorView | null, driver?: DbDriver | undefined) => void
  /** Selection of the editor, else the statement under the cursor, else the tab's text. */
  editorTarget: () => string
  explain: (sql: string, locale: string) => Promise<void>
  explainFromEditor: (locale: string) => Promise<void>
  stopExplain: () => void
  closeExplain: () => void
  /** Replaces what ran (`executed`) with `corrected`; the whole text when it is not found. */
  applyFix: (executed: string, corrected: string) => void
}

export const useCopilotAssist = create<AssistState>((set, get) => ({
  editor: null,
  explainOpen: false,
  explainSql: '',
  explainText: '',
  explainStatus: 'idle',
  explainError: null,
  controller: null,

  registerEditor: (view, driver) => set({ editor: view ? { view, driver } : null }),

  editorTarget: () => {
    const editor = get().editor
    if (editor) {
      const { state } = editor.view
      const { from, to, head } = state.selection.main
      const selected = state.sliceDoc(from, to).trim()
      if (selected) return selected
      const doc = state.doc.toString()
      return statementAt(doc, splitStatementsFor(editor.driver, doc), head)?.text ?? ''
    }
    const { tabs, activeTabId, selection } = useEditorStore.getState()
    return (selection || tabs.find((t) => t.id === activeTabId)?.sql || '').trim()
  },

  explain: async (sql, locale) => {
    get().controller?.abort()
    const { activeConnectionId, activeDatabase } = useEditorStore.getState()
    const text = sql.trim()
    if (!activeConnectionId || !text) {
      set({ explainOpen: true, explainSql: text, explainText: '', explainStatus: 'error', explainError: null, controller: null })
      return
    }
    const controller = new AbortController()
    set({ explainOpen: true, explainSql: text, explainText: '', explainStatus: 'streaming', explainError: null, controller })
    const mine = () => get().controller === controller
    try {
      const body = { connectionId: activeConnectionId, database: activeDatabase ?? undefined, sql: text, locale }
      for await (const chunk of streamExplain(body, controller.signal)) {
        if (!mine()) return
        if (chunk.type === 'text') set((s) => ({ explainText: s.explainText + chunk.text }))
        else if (chunk.type === 'error') { set({ explainStatus: 'error', explainError: chunk.message }); return }
        else if (chunk.type === 'done') break
      }
      if (mine()) set({ explainStatus: 'done' })
    } catch (e) {
      if (!mine()) return
      if (controller.signal.aborted) set({ explainStatus: 'done' })
      else set({ explainStatus: 'error', explainError: e instanceof Error ? e.message : String(e) })
    } finally {
      if (mine()) set({ controller: null })
    }
  },

  explainFromEditor: (locale) => get().explain(get().editorTarget(), locale),

  stopExplain: () => get().controller?.abort(),

  closeExplain: () => {
    get().controller?.abort()
    set({ explainOpen: false, controller: null })
  },

  applyFix: (executed, corrected) => {
    const view = get().editor?.view
    if (view) {
      const doc = view.state.doc.toString()
      const range = locateExecuted(doc, executed, view.state.selection.main.head)
      const insert = fitReplacement(doc, range, corrected)
      view.dispatch({
        changes: { from: range.from, to: range.to, insert },
        selection: { anchor: range.from, head: range.from + insert.length },
        scrollIntoView: true,
      })
      return
    }
    const store = useEditorStore.getState()
    const doc = store.tabs.find((t) => t.id === store.activeTabId)?.sql ?? ''
    const range = locateExecuted(doc, executed)
    store.setSql(doc.slice(0, range.from) + fitReplacement(doc, range, corrected) + doc.slice(range.to))
  },
}))
