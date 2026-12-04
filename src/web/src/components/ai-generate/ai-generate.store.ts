import { create } from 'zustand'

export type AiGenerateTarget = { connectionId: string; database?: string | null | undefined; table: string }

/** The test data generator, opened from a table's context menu. */
export const useAiGenerateStore = create<{ target: AiGenerateTarget | null }>()(() => ({ target: null }))

export function openAiGenerate(target: AiGenerateTarget) {
  useAiGenerateStore.setState({ target })
}

export function closeAiGenerate() {
  useAiGenerateStore.setState({ target: null })
}
