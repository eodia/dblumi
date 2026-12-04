import { create } from 'zustand'

/** What the explorer pre-fills when it opens the dialog on a new backup. */
export type TasksPreset = { connectionId: string; database?: string | null | undefined }

/** The scheduled tasks dialog, opened from the user menu or a connection's context menu. */
export const useTasksStore = create<{ open: boolean; preset: TasksPreset | null }>()(() => ({ open: false, preset: null }))

export function openTasks(preset: TasksPreset | null = null) {
  useTasksStore.setState({ open: true, preset })
}

export function closeTasks() {
  useTasksStore.setState({ open: false, preset: null })
}
