import { create } from 'zustand'
import { useQuery, type QueryClient } from '@tanstack/react-query'
import { toast } from 'sonner'
import type { Connection } from '@/api/connections'
import { apiCollectionsQuery, createRequest, getCollection, updateRequest } from '@/api/api-client'
import type { RunOutcome } from './run'
import { useEditorStore } from '@/stores/editor.store'

// ── Queries ─────────────────────────────────────

/** API collections: the connections of driver `http`. */
export function useApiCollections(enabled = true) {
  return useQuery({ ...apiCollectionsQuery, enabled })
}

export function collectionQuery(id: string) {
  return { queryKey: ['api-collection', id], queryFn: () => getCollection(id) }
}

export function useCollection(id: string | null | undefined, enabled = true) {
  return useQuery({ ...collectionQuery(id ?? ''), enabled: !!id && enabled })
}

// ── Dialogs ─────────────────────────────────────

export type ApiDialog =
  | { kind: 'environments'; collectionId: string }
  | { kind: 'scope'; collectionId: string; folderId: string | null }
  | { kind: 'runner'; collectionId: string; folderId: string | null }
  | { kind: 'datasets'; collectionId: string }
  | { kind: 'import'; collectionId: string | null }
  | { kind: 'history'; collectionId: string }
  | { kind: 'openapiSync'; collectionId: string }
  | { kind: 'docs'; collectionId: string }
  | { kind: 'generate'; collectionId: string; tabId: string | null }
  | { kind: 'collection'; editing: Connection | null }
  | { kind: 'name'; title: string; value: string; onSubmit: (name: string) => void | Promise<void> }
  | { kind: 'confirm'; title: string; message: string; onConfirm: () => void | Promise<void> }

export const useApiDialogStore = create<{ dialog: ApiDialog | null }>()(() => ({ dialog: null }))

export function openApiDialog(dialog: ApiDialog) {
  useApiDialogStore.setState({ dialog })
}

export function closeApiDialog() {
  useApiDialogStore.setState({ dialog: null })
}

// ── Responses (per tab, not persisted) ──────────

export type TabResponse = { loading: boolean; outcome: RunOutcome | null; abort: AbortController | null }

export const useApiResponseStore = create<{ byTab: Record<string, TabResponse> }>()(() => ({ byTab: {} }))

export function setTabResponse(tabId: string, patch: Partial<TabResponse>) {
  useApiResponseStore.setState((s) => {
    const cur = s.byTab[tabId] ?? { loading: false, outcome: null, abort: null }
    return { byTab: { ...s.byTab, [tabId]: { ...cur, ...patch } } }
  })
}

// ── Save ────────────────────────────────────────

/** Accepts both `{ request: {...} }` style responses and bare entities. */
export function unwrap<T>(res: unknown, key: string): T {
  if (res && typeof res === 'object' && key in res) return (res as Record<string, unknown>)[key] as T
  return res as T
}

/** Saves an api tab into its collection (creates the request of a draft). Resolves to false when nothing was saved. */
export async function saveApiTab(tabId: string, qc: QueryClient, messages: { saved: string }): Promise<boolean> {
  const tab = useEditorStore.getState().tabs.find((t) => t.id === tabId)
  const a = tab?.api
  if (!tab || !a) return false
  try {
    if (a.requestId) {
      await updateRequest(a.collectionId, a.requestId, { name: tab.name, spec: a.spec })
      useEditorStore.getState().updateApiTab(tabId, { dirty: false })
    } else {
      const request = unwrap<{ id: string }>(await createRequest(a.collectionId, { name: tab.name, folderId: a.folderId, spec: a.spec }), 'request')
      useEditorStore.getState().updateApiTab(tabId, { requestId: request.id, dirty: false })
    }
    void qc.invalidateQueries({ queryKey: ['api-collection', a.collectionId] })
    toast.success(messages.saved)
    return true
  } catch (e) {
    toast.error(e instanceof Error ? e.message : String(e))
    return false
  }
}
