import { create } from 'zustand'

/**
 * Whether the command palette is open, and with what already typed: it opens from Ctrl+K
 * anywhere, and from the explorer's search field (Ctrl+K or ↓ in it, with what it holds).
 */
type PaletteState = {
  open: boolean
  /** What the field holds on opening — a `>`, the explorer's filter. */
  initial: string
  /** Moves at each opening: the palette starts afresh from `initial`. */
  opened: number
  show: (initial?: string) => void
  hide: () => void
  toggle: () => void
}

export const usePalette = create<PaletteState>((set, get) => ({
  open: false,
  initial: '',
  opened: 0,
  show: (initial = '') => set((s) => ({ open: true, initial, opened: s.opened + 1 })),
  hide: () => set({ open: false }),
  toggle: () => (get().open ? get().hide() : get().show()),
}))

/** Marks an element that keeps Ctrl+K for itself. */
export const KEEPS_MOD_K = 'data-keeps-mod-k'

/**
 * Whether a key is the palette's Ctrl+K (⌘K on a Mac). Listened to in the capture phase,
 * before an editor under the focus takes it; the K is read as typed, else by its place on
 * the keyboard (another layout types another letter there).
 */
export function isPaletteKey(event: KeyboardEvent): boolean {
  if (!(event.ctrlKey || event.metaKey) || event.altKey || event.shiftKey) return false
  const key = event.key.toLowerCase()
  if (key !== 'k' && (/^[a-z]$/u.test(key) || event.code !== 'KeyK')) return false
  const target = event.target as Element | null
  return typeof target?.closest !== 'function' || target.closest(`[${KEEPS_MOD_K}]`) === null
}

/** Explorer nodes to open (`c:…`, `f:…`, `af:…`): what the palette chose, shown in its tree. */
export const useExplorerReveal = create<{ keys: string[]; at: number }>(() => ({ keys: [], at: 0 }))

export function revealInExplorer(keys: string[]) {
  useExplorerReveal.setState((s) => ({ keys, at: s.at + 1 }))
}
