import { api } from './client'
import type { Connection } from './connections'
import type {
  ApiEnvironment,
  ApiFolder,
  ApiHistoryEntry,
  ApiRequest,
  ApiRequestSpec,
  ApiScopeSpec,
  ApiVar,
  CollectionDetail,
  SendRequestBody,
  SendResult,
} from '@/lib/api-client/types'
import type { ImportBundle } from '@/lib/api-client/import'
import type { Dataset, DatasetInput, DatasetSummary } from '@/lib/api-client/datasets'
import type { PersonalVar } from '@/lib/api-client/secrets'

export type {
  ApiEnvironment,
  ApiFolder,
  ApiHistoryEntry,
  ApiRequest,
  CollectionDetail,
  SendRequestBody,
  SendResult,
} from '@/lib/api-client/types'

export type FolderCreateInput = { name: string; parentId?: string | null; spec?: ApiScopeSpec }
export type FolderUpdateInput = { name?: string; parentId?: string | null; sortOrder?: number; spec?: ApiScopeSpec }
export type RequestCreateInput = { name: string; folderId?: string | null; spec: ApiRequestSpec }
export type RequestUpdateInput = { name?: string; folderId?: string | null; sortOrder?: number; spec?: ApiRequestSpec }
export type EnvironmentCreateInput = { name: string; variables?: ApiVar[] }
export type EnvironmentUpdateInput = { name?: string; variables?: ApiVar[]; sortOrder?: number }
export type ImportResult = { folders: number; requests: number; environments: number }
export type GenerateResult = { name: string; spec: ApiRequestSpec }

const base = (id: string) => `/api-collections/${encodeURIComponent(id)}`

export const apiClientKeys = {
  collections: ['api-collections'] as const,
  collection: (id: string) => ['api-collection', id] as const,
  history: (id: string) => ['api-history', id] as const,
}

/** The API collections the user sees (connections whose driver is `http`). */
export const listApiCollections = () =>
  api.get<{ connections: Connection[] }>('/connections?kind=http').then((r) => r.connections)

export const getCollection = (id: string) => api.get<CollectionDetail>(base(id))

export const putCollectionSpec = (id: string, spec: ApiScopeSpec) =>
  api.put<{ spec: ApiScopeSpec }>(`${base(id)}/spec`, { spec }).then((r) => r.spec)

export const createFolder = (id: string, data: FolderCreateInput) =>
  api.post<{ folder: ApiFolder }>(`${base(id)}/folders`, data).then((r) => r.folder)

export const updateFolder = (id: string, folderId: string, data: FolderUpdateInput) =>
  api.put<{ folder: ApiFolder }>(`${base(id)}/folders/${encodeURIComponent(folderId)}`, data).then((r) => r.folder)

/** Its sub-folders and their requests are deleted too. */
export const deleteFolder = (id: string, folderId: string) =>
  api.del<void>(`${base(id)}/folders/${encodeURIComponent(folderId)}`)

export const createRequest = (id: string, data: RequestCreateInput) =>
  api.post<{ request: ApiRequest }>(`${base(id)}/requests`, data).then((r) => r.request)

export const updateRequest = (id: string, requestId: string, data: RequestUpdateInput) =>
  api.put<{ request: ApiRequest }>(`${base(id)}/requests/${encodeURIComponent(requestId)}`, data).then((r) => r.request)

export const deleteRequest = (id: string, requestId: string) =>
  api.del<void>(`${base(id)}/requests/${encodeURIComponent(requestId)}`)

export const createEnvironment = (id: string, data: EnvironmentCreateInput) =>
  api.post<{ environment: ApiEnvironment }>(`${base(id)}/environments`, data).then((r) => r.environment)

export const updateEnvironment = (id: string, envId: string, data: EnvironmentUpdateInput) =>
  api.put<{ environment: ApiEnvironment }>(`${base(id)}/environments/${encodeURIComponent(envId)}`, data).then((r) => r.environment)

export const deleteEnvironment = (id: string, envId: string) =>
  api.del<void>(`${base(id)}/environments/${encodeURIComponent(envId)}`)

// ── Personal values ("valeurs personnelles"): the user's own, encrypted, never returned ──

export const getPersonalVars = (id: string) =>
  api.get<{ personalVars: PersonalVar[] }>(`${base(id)}/personal-vars`).then((r) => r.personalVars)

/** A `null` or empty value deletes the personal value. */
export const putPersonalVar = (id: string, data: { environmentId: string | null; name: string; value: string | null }) =>
  api.put<{ personalVars: PersonalVar[] }>(`${base(id)}/personal-vars`, data).then((r) => r.personalVars)

export const personalVarsQuery = (id: string) => ({
  queryKey: ['api-personal-vars', id] as const,
  queryFn: () => getPersonalVars(id),
  enabled: !!id,
})

/** Network errors come back in `error` (HTTP 200); refusals (403, 404) throw an `ApiError`. */
export const sendRequest = (id: string, body: SendRequestBody) => api.post<SendResult>(`${base(id)}/send`, body)

export const getHistory = (id: string, limit = 100) =>
  api.get<{ history: ApiHistoryEntry[] }>(`${base(id)}/history?limit=${limit}`).then((r) => r.history)

export const clearHistory = (id: string) => api.del<void>(`${base(id)}/history`)

/** One transaction; `bundle.spec`, when given, replaces the collection's settings. */
export const importCollection = (id: string, bundle: ImportBundle) =>
  api.post<ImportResult>(`${base(id)}/import`, {
    ...(bundle.spec ? { spec: bundle.spec } : {}),
    folders: bundle.folders,
    requests: bundle.requests,
    environments: bundle.environments,
  })

/** An OpenAPI / Swagger document fetched by the server (no CORS): http(s) only, 10 MB at most. */
export const fetchOpenApiSpec = (url: string) =>
  api.post<{ contentType: string; text: string; url: string }>('/api-collections/fetch-spec', { url })

export const generateRequest = (id: string, prompt: string, lang?: 'fr' | 'en') =>
  api.post<GenerateResult>(`${base(id)}/generate`, lang ? { prompt, lang } : { prompt })

// ── Datasets ("jeux de données") ─────────────

const datasetPath = (id: string, datasetId: string) => `${base(id)}/datasets/${encodeURIComponent(datasetId)}`
const asDataset = (r: unknown) => (r && typeof r === 'object' && 'dataset' in r ? (r as { dataset: Dataset }).dataset : (r as Dataset))

export const listDatasets = (id: string) =>
  api.get<DatasetSummary[] | { datasets: DatasetSummary[] }>(`${base(id)}/datasets`).then((r) => (Array.isArray(r) ? r : r.datasets ?? []))

export const getDataset = (id: string, datasetId: string) => api.get<unknown>(datasetPath(id, datasetId)).then(asDataset)

export const createDataset = (id: string, data: DatasetInput) => api.post<unknown>(`${base(id)}/datasets`, data).then(asDataset)

export const updateDataset = (id: string, datasetId: string, data: Partial<DatasetInput>) =>
  api.put<unknown>(datasetPath(id, datasetId), data).then(asDataset)

export const deleteDataset = (id: string, datasetId: string) => api.del<void>(datasetPath(id, datasetId))

export const datasetsQuery = (id: string) => ({ queryKey: ['api-datasets', id] as const, queryFn: () => listDatasets(id) })

export const datasetQuery = (id: string, datasetId: string) => ({
  queryKey: ['api-dataset', id, datasetId] as const,
  queryFn: () => getDataset(id, datasetId),
})

export const apiCollectionsQuery = {
  queryKey: apiClientKeys.collections,
  queryFn: listApiCollections,
  staleTime: 30_000,
}

export const apiCollectionQuery = (id: string | null | undefined) => ({
  queryKey: apiClientKeys.collection(id ?? ''),
  queryFn: () => getCollection(id!),
  enabled: !!id,
})

export const apiHistoryQuery = (id: string | null | undefined, limit = 100) => ({
  queryKey: apiClientKeys.history(id ?? ''),
  queryFn: () => getHistory(id!, limit),
  enabled: !!id,
})
