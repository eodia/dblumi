import { create } from 'zustand'
import type { DbTarget } from './editor.store'

export type CompareMode = 'schema' | 'data'

/** What an entry point fills in: the side it was opened from, and the tab. */
export type ComparePreset = { mode?: CompareMode; source?: DbTarget | undefined; target?: DbTarget | undefined }

/** The comparison dialog (schemas / data), opened from the explorer or the command palette. */
export const useCompareStore = create<{ open: boolean; preset: ComparePreset | null }>()(() => ({ open: false, preset: null }))

export function openCompare(preset: ComparePreset = {}) {
  useCompareStore.setState({ open: true, preset })
}

export function closeCompare() {
  useCompareStore.setState({ open: false })
}
