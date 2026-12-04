import { create } from 'zustand'
import { persist } from 'zustand/middleware'

type ApiRuntimeState = {
  /** Runtime variables (set by scripts and post-response vars) per collection id — this page only. */
  vars: Record<string, Record<string, string>>
  /** The selected environment per collection id (persisted). */
  environments: Record<string, string | null>
  /** Merges variables into a collection's runtime variables. */
  set: (collectionId: string, vars: Record<string, string>) => void
  /** Removes one runtime variable. */
  unset: (collectionId: string, name: string) => void
  clear: (collectionId: string) => void
  setEnvironment: (collectionId: string, environmentId: string | null) => void
}

export const useApiRuntimeStore = create<ApiRuntimeState>()(
  persist(
    (set) => ({
      vars: {},
      environments: {},
      set: (collectionId, vars) =>
        set((s) => ({ vars: { ...s.vars, [collectionId]: { ...s.vars[collectionId], ...vars } } })),
      unset: (collectionId, name) =>
        set((s) => {
          const current = { ...s.vars[collectionId] }
          delete current[name]
          return { vars: { ...s.vars, [collectionId]: current } }
        }),
      clear: (collectionId) =>
        set((s) => {
          const vars = { ...s.vars }
          delete vars[collectionId]
          return { vars }
        }),
      setEnvironment: (collectionId, environmentId) =>
        set((s) => ({ environments: { ...s.environments, [collectionId]: environmentId } })),
    }),
    {
      name: 'dblumi-api-runtime',
      partialize: (state) => ({ environments: state.environments }),
    },
  ),
)

export const EMPTY_RUNTIME_VARS: Record<string, string> = Object.freeze({}) as Record<string, string>

export function selectRuntimeVars(collectionId: string) {
  return (s: ApiRuntimeState) => s.vars[collectionId] ?? EMPTY_RUNTIME_VARS
}

export function selectEnvironment(collectionId: string) {
  return (s: ApiRuntimeState) => s.environments[collectionId] ?? null
}
