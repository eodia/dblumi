import { sendRequest } from '@/api/api-client'
import type {
  ApiFolder, ApiRequest, ApiRequestSpec, ApiScopeSpec, CollectionDetail, KV, ScriptRequest, ScriptResponse, SendResult, TestResult,
} from '@/lib/api-client/types'
import { runScript, type ScriptIteration } from '@/lib/api-client/sandbox'
import { evalExpr, runAsserts } from '@/lib/api-client/asserts'
import { useApiRuntimeStore } from '@/lib/api-client/runtime.store'

export type RunOutcome = {
  result: SendResult | null
  tests: TestResult[]
  logs: string[]
  errors: string[]
  /** The spec actually sent (after the pre-request scripts). */
  sent: ApiRequestSpec
}

/** The folder chain of a folder, root first. */
export function folderChain(folders: ApiFolder[], folderId: string | null): ApiFolder[] {
  const byId = new Map(folders.map((f) => [f.id, f]))
  const out: ApiFolder[] = []
  const seen = new Set<string>()
  let cur = folderId ? byId.get(folderId) : undefined
  while (cur && !seen.has(cur.id)) {
    seen.add(cur.id)
    out.unshift(cur)
    cur = cur.parentId ? byId.get(cur.parentId) : undefined
  }
  return out
}

/** The scopes of a request, collection first then its folders root first. */
function scopesOf(detail: CollectionDetail | undefined, folderId: string | null): ApiScopeSpec[] {
  if (!detail) return []
  return [detail.collection.spec, ...folderChain(detail.folders, folderId).map((f) => f.spec)]
}

/** Variable values known client-side, lowest precedence first (secrets are never sent to the browser). */
export function knownVariables(detail: CollectionDetail | undefined, folderId: string | null, environmentId: string | null, runtime: Record<string, string>): Record<string, string> {
  const out: Record<string, string> = {}
  if (detail?.collection.baseUrl) out.baseUrl = detail.collection.baseUrl
  const add = (vars: { name: string; value: string | null; enabled: boolean; secret?: boolean }[]) => {
    for (const v of vars) if (v.enabled && v.name && v.value !== null && !(v.secret && !v.value)) out[v.name] = v.value
  }
  // Bruno's precedence: collection < environment < folders (root first) < runtime.
  const [collectionScope, ...folderScopes] = scopesOf(detail, folderId)
  if (collectionScope) add(collectionScope.vars)
  const env = detail?.environments.find((e) => e.id === environmentId)
  if (env) add(env.variables)
  for (const s of folderScopes) add(s.vars)
  Object.assign(out, runtime)
  return out
}

function envVarsOf(detail: CollectionDetail | undefined, environmentId: string | null): Record<string, string> {
  const out: Record<string, string> = {}
  const env = detail?.environments.find((e) => e.id === environmentId)
  for (const v of env?.variables ?? []) if (v.enabled && v.name && v.value) out[v.name] = v.value
  return out
}

function kvRecord(rows: KV[]): Record<string, string> {
  const out: Record<string, string> = {}
  for (const r of rows) if (r.enabled && r.name) out[r.name] = r.value
  return out
}

function scriptBody(spec: ApiRequestSpec): unknown {
  const b = spec.body
  if (b.mode === 'json') {
    try { return JSON.parse(b.content) } catch { return b.content }
  }
  if (b.mode === 'text' || b.mode === 'xml') return b.content
  if (b.mode === 'form') return kvRecord(b.fields)
  if (b.mode === 'graphql') return { query: b.query, variables: b.variables }
  return undefined
}

function toScriptRequest(spec: ApiRequestSpec): ScriptRequest {
  return { method: spec.method, url: spec.url, headers: kvRecord(spec.headers), body: scriptBody(spec) }
}

/** Applies what a pre-request script changed to the spec. */
function applyScriptRequest(spec: ApiRequestSpec, before: ScriptRequest, after: ScriptRequest): ApiRequestSpec {
  const next: ApiRequestSpec = { ...spec, method: after.method || spec.method, url: after.url }
  const lower = (r: Record<string, string>) => new Map(Object.entries(r).map(([k, v]) => [k.toLowerCase(), v]))
  const prev = lower(before.headers)
  const cur = lower(after.headers)
  if (prev.size !== cur.size || [...cur].some(([k, v]) => prev.get(k) !== v)) {
    const kept = spec.headers.filter((h) => !h.enabled || cur.has(h.name.toLowerCase()))
      .map((h) => (h.enabled && cur.has(h.name.toLowerCase()) ? { ...h, value: cur.get(h.name.toLowerCase())! } : h))
    const known = new Set(kept.filter((h) => h.enabled).map((h) => h.name.toLowerCase()))
    for (const [name, value] of Object.entries(after.headers)) {
      if (!known.has(name.toLowerCase())) kept.push({ name, value, enabled: true })
    }
    next.headers = kept
  }
  if (JSON.stringify(before.body) !== JSON.stringify(after.body)) {
    const b = after.body
    if (b === undefined || b === null) next.body = { mode: 'none' }
    else if (typeof b === 'string') next.body = spec.body.mode === 'xml' || spec.body.mode === 'text' || spec.body.mode === 'json' ? { mode: spec.body.mode, content: b } : { mode: 'text', content: b }
    else next.body = { mode: 'json', content: JSON.stringify(b, null, 2) }
  }
  return next
}

export function headerRecord(headers: [string, string][] | undefined): Record<string, string> {
  const out: Record<string, string> = {}
  for (const [k, v] of headers ?? []) {
    const key = k.toLowerCase()
    out[key] = out[key] !== undefined ? `${out[key]}, ${v}` : v
  }
  return out
}

export function toScriptResponse(r: SendResult): ScriptResponse {
  const base = { status: r.status ?? 0, statusText: r.statusText ?? '', headers: headerRecord(r.headers), responseTime: r.durationMs, size: r.sizeBytes }
  // A binary body is not text: `res.body` is null, the bytes are in `res.bodyBase64`.
  if (r.bodyBase64 !== undefined || r.binary) return { ...base, body: null, ...(r.bodyBase64 !== undefined ? { bodyBase64: r.bodyBase64 } : {}) }
  let body: unknown = r.body ?? ''
  if (typeof r.body === 'string') {
    try { body = JSON.parse(r.body) } catch { body = r.body }
  }
  return { ...base, body }
}

function stringify(v: unknown): string {
  if (v === undefined || v === null) return ''
  return typeof v === 'string' ? v : JSON.stringify(v)
}

class Aborted extends Error {}

function abortable<T>(p: Promise<T>, signal: AbortSignal | undefined): Promise<T> {
  if (!signal) return p
  return new Promise<T>((resolve, reject) => {
    if (signal.aborted) return reject(new Aborted())
    signal.addEventListener('abort', () => reject(new Aborted()), { once: true })
    p.then(resolve, reject)
  })
}

export function isAborted(e: unknown): boolean {
  return e instanceof Aborted
}

/**
 * The full send of a request: pre-request scripts (collection, folders, request),
 * the server call, post-response vars, post scripts, tests and asserts.
 * Runtime variables are written to the runtime store as they are produced.
 */
export async function executeRequest(opts: {
  collectionId: string
  detail: CollectionDetail | undefined
  spec: ApiRequestSpec
  requestId: string | null
  folderId: string | null
  name?: string | undefined
  environmentId: string | null
  signal?: AbortSignal | undefined
  /** The runner's iteration: its dataset row overrides every other variable and is `dblumi.iteration` in scripts. */
  iteration?: ScriptIteration | undefined
}): Promise<RunOutcome> {
  const { collectionId, detail, folderId, environmentId, signal } = opts
  const store = useApiRuntimeStore.getState()
  const runtime = (): Record<string, string> => ({ ...(useApiRuntimeStore.getState().vars[collectionId] ?? {}) })
  const setRuntime = (vars: Record<string, string>) => { if (Object.keys(vars).length) store.set(collectionId, vars) }
  const logs: string[] = []
  const errors: string[] = []
  const tests: TestResult[] = []
  const scopes = scopesOf(detail, folderId)
  let envVars = envVarsOf(detail, environmentId)
  const envBase = { ...envVars }
  const iteration = opts.iteration
  const varsNow = () => ({ ...knownVariables(detail, folderId, environmentId, runtime()), ...iteration?.data })

  const collectEnvChanges = (next: Record<string, string>) => {
    const changed: Record<string, string> = {}
    for (const [k, v] of Object.entries(next)) if (envBase[k] !== v) changed[k] = v
    envVars = next
    setRuntime(changed)
  }

  // Pre-request scripts.
  let spec = opts.spec
  const preScripts = [...scopes.map((s) => s.script.pre), spec.script.pre].filter((c) => c.trim())
  for (const code of preScripts) {
    const before = toScriptRequest(spec)
    const out = await abortable(runScript({ code, phase: 'pre', req: before, vars: varsNow(), envVars, iteration }), signal)
    logs.push(...out.logs)
    tests.push(...out.tests)
    if (out.error) {
      errors.push(out.error)
      return { result: null, tests, logs, errors, sent: spec }
    }
    setRuntime(out.runtimeVars)
    collectEnvChanges(out.envVars)
    spec = applyScriptRequest(spec, before, out.req)
  }

  const result = await abortable(sendRequest(collectionId, {
    spec,
    requestId: opts.requestId,
    folderId,
    ...(opts.name !== undefined ? { name: opts.name } : {}),
    environmentId,
    runtimeVars: { ...runtime(), ...iteration?.data },
  }), signal)
  if (result.error) return { result, tests, logs, errors, sent: spec }

  const res = toScriptResponse(result)

  // Post-response variables.
  const post: Record<string, string> = {}
  for (const rule of spec.vars.post) {
    if (!rule.enabled || !rule.name) continue
    try {
      post[rule.name] = stringify(evalExpr(rule.value, res, varsNow()))
    } catch (e) {
      errors.push(`${rule.name}: ${e instanceof Error ? e.message : String(e)}`)
    }
  }
  setRuntime(post)

  const req = toScriptRequest(spec)
  const postScripts = [...scopes.map((s) => s.script.post), spec.script.post].filter((c) => c.trim())
  for (const code of postScripts) {
    const out = await abortable(runScript({ code, phase: 'post', req, res, vars: varsNow(), envVars, iteration }), signal)
    logs.push(...out.logs)
    tests.push(...out.tests)
    if (out.error) errors.push(out.error)
    setRuntime(out.runtimeVars)
    collectEnvChanges(out.envVars)
  }

  const testScripts = [...scopes.map((s) => s.tests), spec.tests].filter((c) => c.trim())
  for (const code of testScripts) {
    const out = await abortable(runScript({ code, phase: 'tests', req, res, vars: varsNow(), envVars, iteration }), signal)
    logs.push(...out.logs)
    tests.push(...out.tests)
    if (out.error) errors.push(out.error)
    setRuntime(out.runtimeVars)
    collectEnvChanges(out.envVars)
  }

  tests.push(...runAsserts(spec.asserts.filter((a) => a.enabled), res, varsNow()))
  return { result, tests, logs, errors, sent: spec }
}

const bySort = <T extends { sortOrder: number; name: string }>(a: T, b: T) => a.sortOrder - b.sortOrder || a.name.localeCompare(b.name)

/** Direct children of a folder (or of the collection root), sorted like the explorer. */
export function childrenOf(detail: CollectionDetail | undefined, folderId: string | null): { folders: ApiFolder[]; requests: ApiRequest[] } {
  if (!detail) return { folders: [], requests: [] }
  return {
    folders: detail.folders.filter((f) => f.parentId === folderId).sort(bySort),
    requests: detail.requests.filter((r) => r.folderId === folderId).sort(bySort),
  }
}

/** Every request under a folder (or the whole collection), in run order: requests first, then sub-folders. */
export function orderedRequests(detail: CollectionDetail | undefined, folderId: string | null, seen = new Set<string>()): ApiRequest[] {
  if (folderId) {
    if (seen.has(folderId)) return []
    seen.add(folderId)
  }
  const { folders, requests } = childrenOf(detail, folderId)
  return [...requests, ...folders.flatMap((f) => orderedRequests(detail, f.id, seen))]
}
