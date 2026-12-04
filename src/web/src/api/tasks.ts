import { api, ApiError } from './client'

export type TaskKind = 'backup' | 'sql' | 'api_run'
export type RunStatus = 'running' | 'success' | 'error'

export type TaskOptions = {
  /** Backup: the tables to dump (all when absent or empty). */
  tables?: string[]
  includeData?: boolean
  compress?: boolean
  /** SQL kind: the script to run. */
  sql?: string
  /** API run: the collection (also the task's connectionId) and what to run in it. */
  collectionId?: string
  folderId?: string | null
  environmentId?: string | null
  datasetId?: string | null
  stopOnFailure?: boolean
}

export type ScheduledTask = {
  id: string
  userId: string
  ownerEmail: string | null
  ownerName: string | null
  name: string
  kind: TaskKind
  connectionId: string
  connectionName: string | null
  database: string | null
  options: TaskOptions
  cron: string
  timezone: string
  enabled: boolean
  retention: number
  lastRunAt: string | null
  lastStatus: RunStatus | null
  nextRunAt: string | null
  createdAt: string
  updatedAt: string
  running?: boolean
}

export type TaskRun = {
  id: string
  taskId: string
  startedAt: string
  finishedAt: string | null
  status: RunStatus
  message: string | null
  fileName: string | null
  sizeBytes: number | null
}

export type TaskInput = {
  name: string
  kind: TaskKind
  connectionId: string
  database?: string | null
  options: TaskOptions
  cron: string
  timezone: string
  enabled: boolean
  retention: number
}

export const tasksApi = {
  list: () => api.get<{ tasks: ScheduledTask[] }>('/tasks'),
  create: (input: TaskInput) => api.post<{ task: ScheduledTask }>('/tasks', input),
  update: (id: string, input: TaskInput) => api.put<{ task: ScheduledTask }>(`/tasks/${id}`, input),
  delete: (id: string) => api.del<void>(`/tasks/${id}`),
  run: (id: string) => api.post<{ run: TaskRun }>(`/tasks/${id}/run`),
  runs: (id: string) => api.get<{ runs: TaskRun[] }>(`/tasks/${id}/runs`),
  preview: (cron: string, timezone: string) =>
    api.post<{ nextRuns: string[] }>('/tasks/schedule-preview', { cron, timezone }),
}

/** Saves the backup file of a run (the download needs the session cookie, hence fetch). */
export async function downloadRun(run: TaskRun) {
  const res = await fetch(`/api/v1/tasks/runs/${run.id}/download`, { credentials: 'include' })
  if (!res.ok) {
    const body = await res.json().catch(() => ({}))
    throw new ApiError(res.status, body?.message ?? body?.title ?? `${res.status} ${res.statusText}`, body)
  }
  const blob = await res.blob()
  const url = URL.createObjectURL(blob)
  const a = document.createElement('a')
  a.href = url
  a.download = run.fileName ?? 'backup.sql'
  document.body.appendChild(a)
  a.click()
  a.remove()
  setTimeout(() => URL.revokeObjectURL(url), 10_000)
}
