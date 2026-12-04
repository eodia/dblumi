import { api } from './client'

/**
 * A folder of the explorer: personal (its connections are filed in it for this
 * user only) or `shared` (for everyone, kept by those who manage connections).
 */
export type ConnectionFolder = {
  id: string
  parentId: string | null
  name: string
  color: string | null
  icon: string | null
  sortOrder: number
  shared: boolean
}

/** `shared` only counts at the top: a sub-folder is of its parent's kind. */
export type FolderInput = { name: string; parentId?: string | null; color?: string | null; icon?: string | null; shared?: boolean }

export const connectionFoldersApi = {
  /** The folders, and where each filed connection is (`items`: connection → folder). */
  list: () => api.get<{ folders: ConnectionFolder[]; items: Record<string, string> }>('/connection-folders'),
  create: (data: FolderInput) => api.post<{ folder: ConnectionFolder }>('/connection-folders', data),
  update: (id: string, data: Partial<FolderInput> & { sortOrder?: number }) =>
    api.patch<{ folder: ConnectionFolder }>(`/connection-folders/${id}`, data),
  /** Its content goes up to its parent. */
  remove: (id: string) => api.del<void>(`/connection-folders/${id}`),
  /** `folderId` null: back to the root (out of its shared folder too, for those who manage connections). */
  place: (connectionId: string, folderId: string | null) =>
    api.put<void>(`/connection-folders/items/${connectionId}`, { folderId }),
}

export const connectionFoldersQuery = {
  queryKey: ['connection-folders'] as const,
  queryFn: connectionFoldersApi.list,
  staleTime: 60_000,
}
