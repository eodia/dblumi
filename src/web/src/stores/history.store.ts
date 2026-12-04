import { create } from 'zustand'

/** The query history panel is open (not persisted). */
export const useHistoryStore = create<{ open: boolean }>()(() => ({ open: false }))

export function setHistoryOpen(open: boolean) {
  useHistoryStore.setState({ open })
}
