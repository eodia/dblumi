import type { QueryClient } from '@tanstack/react-query'
import { toast } from 'sonner'
import {
  createFolder, createRequest, deleteFolder, deleteRequest, updateFolder, updateRequest,
} from '@/api/api-client'
import { toBrunoJson, toPostman } from '@/lib/api-client/export'
import { toOpenApi, toOpenApiYaml } from '@/lib/api-client/to-openapi'
import { toCurl } from '@/lib/api-client/curl'
import { defaultRequestSpec, type ApiRequest, type CollectionDetail } from '@/lib/api-client/types'
import { selectEnvironment, useApiRuntimeStore } from '@/lib/api-client/runtime.store'
import { useEditorStore } from '@/stores/editor.store'
import { copyText } from '@/lib/utils'
import { collectionQuery, unwrap } from './api.store'
import { errorMessage } from './common'
import { knownVariables } from './run'


const refresh = (qc: QueryClient, id: string) => qc.invalidateQueries({ queryKey: ['api-collection', id] })

async function guard<T>(fn: () => Promise<T>): Promise<T | undefined> {
  try {
    return await fn()
  } catch (e) {
    toast.error(errorMessage(e))
    return undefined
  }
}

export function newRequestDraft(collectionId: string, folderId: string | null, name: string) {
  useEditorStore.getState().openApiDraft(collectionId, { name, folderId, spec: defaultRequestSpec() })
}

export function openRequest(collectionId: string, r: ApiRequest) {
  useEditorStore.getState().openApiRequest(collectionId, { id: r.id, name: r.name, folderId: r.folderId, spec: r.spec })
}

export async function newFolder(qc: QueryClient, collectionId: string, parentId: string | null, name: string) {
  await guard(async () => {
    await createFolder(collectionId, { name, parentId })
    await refresh(qc, collectionId)
  })
}

export async function renameFolder(qc: QueryClient, collectionId: string, folderId: string, name: string) {
  await guard(async () => {
    await updateFolder(collectionId, folderId, { name })
    await refresh(qc, collectionId)
  })
}

export async function removeFolder(qc: QueryClient, collectionId: string, folderId: string) {
  await guard(async () => {
    await deleteFolder(collectionId, folderId)
    await refresh(qc, collectionId)
  })
}

export async function renameRequest(qc: QueryClient, collectionId: string, r: ApiRequest, name: string) {
  await guard(async () => {
    await updateRequest(collectionId, r.id, { name })
    const tab = useEditorStore.getState().tabs.find((x) => x.api?.collectionId === collectionId && x.api.requestId === r.id)
    if (tab) useEditorStore.getState().updateApiTab(tab.id, { name })
    await refresh(qc, collectionId)
  })
}

export async function duplicateRequest(qc: QueryClient, collectionId: string, r: ApiRequest, name: string) {
  await guard(async () => {
    const created = unwrap<ApiRequest>(await createRequest(collectionId, { name, folderId: r.folderId, spec: r.spec }), 'request')
    await refresh(qc, collectionId)
    if (created?.id) openRequest(collectionId, { ...r, ...created, name, spec: r.spec })
  })
}

export async function removeRequest(qc: QueryClient, collectionId: string, r: ApiRequest) {
  await guard(async () => {
    await deleteRequest(collectionId, r.id)
    // The open tab becomes a draft: its content is not lost.
    const tab = useEditorStore.getState().tabs.find((x) => x.api?.collectionId === collectionId && x.api.requestId === r.id)
    if (tab) useEditorStore.getState().updateApiTab(tab.id, { requestId: null, dirty: true })
    await refresh(qc, collectionId)
  })
}

export async function copyRequestAsCurl(detail: CollectionDetail | undefined, collectionId: string, r: ApiRequest, copiedMessage: string) {
  const envId = selectEnvironment(collectionId)(useApiRuntimeStore.getState())
  const runtime = useApiRuntimeStore.getState().vars[collectionId] ?? {}
  const vars = knownVariables(detail, r.folderId, envId, runtime)
  try {
    await copyText(toCurl(r.spec, vars))
    toast.success(copiedMessage)
  } catch (e) {
    toast.error(errorMessage(e))
  }
}

function download(filename: string, data: unknown) {
  downloadText(filename, JSON.stringify(data, null, 2), 'application/json')
}

export function downloadText(filename: string, text: string, type: string) {
  const blob = new Blob([text], { type })
  const url = URL.createObjectURL(blob)
  const a = document.createElement('a')
  a.href = url
  a.download = filename
  document.body.appendChild(a)
  a.click()
  a.remove()
  setTimeout(() => URL.revokeObjectURL(url), 1000)
}

export const safeFileName = (name: string) => (name || 'collection').replace(/[\\/:*?"<>|]+/g, '_')

export async function exportCollection(qc: QueryClient, collectionId: string, format: 'postman' | 'bruno' | 'openapi-json' | 'openapi-yaml') {
  await guard(async () => {
    const detail = await qc.fetchQuery(collectionQuery(collectionId))
    const safe = safeFileName(detail.collection.name)
    if (format === 'postman') download(`${safe}.postman_collection.json`, toPostman(detail))
    else if (format === 'openapi-json') download(`${safe}.openapi.json`, toOpenApi(detail))
    else if (format === 'openapi-yaml') downloadText(`${safe}.openapi.yaml`, toOpenApiYaml(detail), 'application/yaml')
    else download(`${safe}.bruno.json`, toBrunoJson(detail))
  })
}
