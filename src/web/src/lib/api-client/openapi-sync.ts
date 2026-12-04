// OpenAPI origin of the imported requests and the resync of a collection with its OpenAPI document:
// the diff (added / changed / removed operations) and the merge that keeps what the user owns.

import type { ImportBundle } from './import'
import type { ApiCollectionOpenApi, ApiRequestOpenApi, ApiRequestSpec, CollectionDetail, KV } from './types'

/** A short, stable hash (FNV-1a, 32 bits) of a text, to know whether an imported part was edited since. */
export function hashText(s: string): string {
  let h = 0x811c9dc5
  for (let i = 0; i < s.length; i++) {
    h ^= s.charCodeAt(i)
    h = Math.imul(h, 0x01000193)
  }
  return (h >>> 0).toString(16).padStart(8, '0')
}

export function bodyHash(spec: ApiRequestSpec): string {
  return hashText(JSON.stringify(spec.body))
}

export function operationKey(method: string, path: string): string {
  return `${method.toUpperCase()} ${path}`
}

/** The origin recorded on a request built from the operation `method path`. */
export function openApiOrigin(spec: ApiRequestSpec, path: string, operationId?: string): ApiRequestOpenApi {
  const o: ApiRequestOpenApi = {
    key: operationKey(spec.method, path),
    params: spec.params.map((p) => p.name),
    headers: spec.headers.map((h) => h.name),
    bodyHash: bodyHash(spec),
  }
  if (operationId) o.operationId = operationId
  if (spec.docs) o.docsHash = hashText(spec.docs)
  return o
}

/** Whether a bundle comes from an OpenAPI document (its requests carry an origin). */
export function isOpenApiBundle(bundle: ImportBundle): boolean {
  return bundle.requests.some((r) => !!r.spec.openapi)
}

/** Records on the bundle's collection settings where the OpenAPI document came from. */
export function withOpenApiSource(bundle: ImportBundle, source: { url?: string; fileName?: string }, now = new Date()): ImportBundle {
  if (!isOpenApiBundle(bundle) || !bundle.spec) return bundle
  const openapi: ApiCollectionOpenApi = { importedAt: now.toISOString() }
  if (source.url) openapi.url = source.url
  else if (source.fileName) openapi.fileName = source.fileName
  else return bundle
  return { ...bundle, spec: { ...bundle.spec, openapi } }
}

// ── Diff ──

export type SyncField = 'method' | 'url' | 'params' | 'headers' | 'body' | 'docs' | 'vars'

export type SyncAdded = { key: string; name: string; folderName: string | null; spec: ApiRequestSpec }
export type SyncChanged = {
  key: string
  requestId: string
  name: string
  fields: SyncField[]
  /** Parts left as they are because the user edited them. */
  kept: ('body' | 'docs')[]
  spec: ApiRequestSpec
}
export type SyncRemoved = { key: string; requestId: string; name: string; method: string; url: string }
export type SyncPlan = {
  added: SyncAdded[]
  changed: SyncChanged[]
  removed: SyncRemoved[]
  /** Requests imported before origins were recorded, unchanged otherwise: they only get their origin. */
  adopted: { requestId: string; spec: ApiRequestSpec }[]
  unchanged: number
}

/**
 * `current` updated with `incoming` (the same operation, re-imported): method, URL, query parameters and headers of
 * the document (values the user filled kept), body and docs unless edited since the import. Auth, variables (new
 * path parameters added), scripts, tests, assertions, settings and the parameters/headers the user added are kept.
 */
export function mergeRequest(current: ApiRequestSpec, incoming: ApiRequestSpec): { spec: ApiRequestSpec; kept: ('body' | 'docs')[] } {
  const origin = current.openapi
  const kept: ('body' | 'docs')[] = []
  const mergeKV = (cur: KV[], inc: KV[], imported: string[] | undefined): KV[] => {
    const known = new Set(imported ?? [])
    const out = inc.map((n) => {
      const c = cur.find((x) => x.name.toLowerCase() === n.name.toLowerCase())
      if (!c) return n
      const kv: KV = { ...n, value: c.value, enabled: c.enabled }
      if (!n.description && c.description) kv.description = c.description
      return kv
    })
    const userOwned = cur.filter(
      (c) => !inc.some((n) => n.name.toLowerCase() === c.name.toLowerCase()) && (!origin || !known.has(c.name)),
    )
    return [...out, ...userOwned]
  }

  const bodyEdited = current.body.mode !== 'none' && (origin?.bodyHash ? origin.bodyHash !== bodyHash(current) : true)
  const docsEdited = !!current.docs && current.docs !== incoming.docs && (!origin?.docsHash || origin.docsHash !== hashText(current.docs))
  if (bodyEdited && JSON.stringify(current.body) !== JSON.stringify(incoming.body)) kept.push('body')
  if (docsEdited) kept.push('docs')

  const pre = [...current.vars.pre]
  for (const v of incoming.vars.pre) if (!pre.some((p) => p.name === v.name)) pre.push(v)

  const spec: ApiRequestSpec = {
    ...current,
    method: incoming.method,
    url: incoming.url,
    params: mergeKV(current.params, incoming.params, origin?.params),
    headers: mergeKV(current.headers, incoming.headers, origin?.headers),
    body: bodyEdited ? current.body : incoming.body,
    docs: docsEdited ? current.docs : incoming.docs,
    vars: { pre, post: current.vars.post },
  }
  if (incoming.openapi) spec.openapi = incoming.openapi
  return { spec, kept }
}

function changedFields(a: ApiRequestSpec, b: ApiRequestSpec): SyncField[] {
  const fields: SyncField[] = []
  const same = (x: unknown, y: unknown) => JSON.stringify(x) === JSON.stringify(y)
  if (a.method !== b.method) fields.push('method')
  if (a.url !== b.url) fields.push('url')
  if (!same(a.params, b.params)) fields.push('params')
  if (!same(a.headers, b.headers)) fields.push('headers')
  if (!same(a.body, b.body)) fields.push('body')
  if (a.docs !== b.docs) fields.push('docs')
  if (!same(a.vars, b.vars)) fields.push('vars')
  return fields
}

/**
 * Compares a collection with its re-imported OpenAPI document. Requests are matched on their origin's key
 * (`METHOD /path`), then on the operationId (a moved path), then — for requests imported before origins were
 * recorded — on the same method and URL. Only requests with an origin can be reported removed.
 */
export function diffOpenApi(detail: Pick<CollectionDetail, 'requests' | 'folders'>, bundle: ImportBundle): SyncPlan {
  const plan: SyncPlan = { added: [], changed: [], removed: [], adopted: [], unchanged: 0 }
  const matched = new Set<string>()
  const folderName = (ref: string | null) => (ref ? bundle.folders.find((f) => f.ref === ref)?.name ?? null : null)

  for (const inc of bundle.requests) {
    const origin = inc.spec.openapi
    if (!origin) continue
    const free = detail.requests.filter((r) => !matched.has(r.id))
    const found =
      free.find((r) => r.spec.openapi?.key === origin.key) ??
      (origin.operationId ? free.find((r) => r.spec.openapi?.operationId === origin.operationId) : undefined) ??
      free.find((r) => !r.spec.openapi && r.spec.method === inc.spec.method && r.spec.url === inc.spec.url)
    if (!found) {
      plan.added.push({ key: origin.key, name: inc.name, folderName: folderName(inc.folderRef), spec: inc.spec })
      continue
    }
    matched.add(found.id)
    const { spec, kept } = mergeRequest(found.spec, inc.spec)
    const fields = changedFields(found.spec, spec)
    if (fields.length > 0) {
      plan.changed.push({ key: origin.key, requestId: found.id, name: found.name, fields, kept, spec })
    } else {
      plan.unchanged++
      if (!found.spec.openapi) plan.adopted.push({ requestId: found.id, spec })
    }
  }
  for (const r of detail.requests) {
    if (matched.has(r.id) || !r.spec.openapi) continue
    plan.removed.push({ key: r.spec.openapi.key, requestId: r.id, name: r.name, method: r.spec.method, url: r.spec.url })
  }
  return plan
}
