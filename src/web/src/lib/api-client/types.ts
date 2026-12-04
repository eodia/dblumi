// Shared types of the API client (collections of HTTP requests), mirrored by the server's JSON.

export type KV = { name: string; value: string; enabled: boolean; description?: string }

export type ApiAuth =
  | { type: 'inherit' }
  | { type: 'none' }
  | { type: 'bearer'; token: string }
  | { type: 'basic'; username: string; password: string }
  | { type: 'apikey'; key: string; value: string; in: 'header' | 'query' }

export type ApiAuthType = ApiAuth['type']

export type MultipartField = KV & {
  type: 'text' | 'file'
  fileName?: string
  fileBase64?: string
  contentType?: string
}

export type ApiBody =
  | { mode: 'none' }
  | { mode: 'json' | 'text' | 'xml'; content: string }
  | { mode: 'form'; fields: KV[] }
  | { mode: 'multipart'; fields: MultipartField[] }
  | { mode: 'graphql'; query: string; variables: string }
  | { mode: 'binary'; fileName?: string; fileBase64?: string; contentType?: string }

export type ApiBodyMode = ApiBody['mode']

/** A file sent as a body (binary mode, multipart file) at most, like the server. */
export const MAX_UPLOAD_BYTES = 5 * 1024 * 1024

/**
 * `vars.pre`: the value is a template ("Bearer {{token}}"), resolved by the server.
 * `vars.post`: the value is an expression on the response (`res.body.id`), evaluated by the client.
 */
export type ApiVarRule = { name: string; value: string; enabled: boolean }

export type AssertOp =
  | 'eq' | 'neq' | 'gt' | 'gte' | 'lt' | 'lte' | 'contains' | 'notContains' | 'matches' | 'startsWith' | 'endsWith'
  | 'isDefined' | 'isUndefined' | 'isNull' | 'isTruthy' | 'isFalsy' | 'isNumber' | 'isString' | 'isBoolean' | 'isArray'
  | 'isObject' | 'isEmpty' | 'isNotEmpty' | 'length'

export const ASSERT_OPS: readonly AssertOp[] = [
  'eq', 'neq', 'gt', 'gte', 'lt', 'lte', 'contains', 'notContains', 'matches', 'startsWith', 'endsWith',
  'isDefined', 'isUndefined', 'isNull', 'isTruthy', 'isFalsy', 'isNumber', 'isString', 'isBoolean', 'isArray',
  'isObject', 'isEmpty', 'isNotEmpty', 'length',
]

/** The operators that take no value. */
export const UNARY_ASSERT_OPS: readonly AssertOp[] = [
  'isDefined', 'isUndefined', 'isNull', 'isTruthy', 'isFalsy', 'isNumber', 'isString', 'isBoolean', 'isArray',
  'isObject', 'isEmpty', 'isNotEmpty',
]

export type ApiAssert = { expr: string; op: AssertOp; value: string; enabled: boolean }

/**
 * The OpenAPI operation a request was imported from (for the resync): `key` is `METHOD /path`; `params` and
 * `headers` the names the import created; the hashes those of the imported docs and body (edited when they differ).
 */
export type ApiRequestOpenApi = {
  key: string
  operationId?: string
  params?: string[]
  headers?: string[]
  docsHash?: string
  bodyHash?: string
}

/** The OpenAPI document a collection was imported from. */
export type ApiCollectionOpenApi = { url?: string; fileName?: string; importedAt?: string }

export type ApiRequestSpec = {
  method: string
  url: string
  params: KV[]
  headers: KV[]
  body: ApiBody
  auth: ApiAuth
  vars: { pre: ApiVarRule[]; post: ApiVarRule[] }
  asserts: ApiAssert[]
  script: { pre: string; post: string }
  tests: string
  docs: string
  settings: { timeoutMs?: number; followRedirects?: boolean }
  openapi?: ApiRequestOpenApi
}

export type ApiVar = { name: string; value: string | null; secret: boolean; enabled: boolean; hasValue?: boolean }

export type ApiScopeSpec = {
  headers: KV[]
  auth: ApiAuth
  vars: ApiVar[]
  script: { pre: string; post: string }
  tests: string
  docs: string
  /** Collection only. */
  openapi?: ApiCollectionOpenApi
}

export type ApiFolder = { id: string; parentId: string | null; name: string; spec: ApiScopeSpec; sortOrder: number }

export type ApiRequest = {
  id: string
  folderId: string | null
  name: string
  method: string
  url: string
  spec: ApiRequestSpec
  sortOrder: number
  updatedAt: string
}

export type ApiEnvironment = { id: string; name: string; variables: ApiVar[]; sortOrder: number }

export type ApiCollectionInfo = { id: string; name: string; baseUrl: string | null; spec: ApiScopeSpec }

/** `GET /api-collections/{id}`. */
export type CollectionDetail = {
  collection: ApiCollectionInfo
  folders: ApiFolder[]
  requests: ApiRequest[]
  environments: ApiEnvironment[]
  access: 'read' | 'write'
}

export type ApiHistoryEntry = {
  id: string
  requestId: string | null
  name: string | null
  method: string
  url: string
  status: number | null
  error: string | null
  durationMs: number
  sizeBytes: number
  at: string
}

export type SendRequestBody = {
  spec: ApiRequestSpec
  requestId?: string | null
  folderId?: string | null
  name?: string
  environmentId?: string | null
  runtimeVars?: Record<string, string>
}

export type SendResult = {
  status?: number
  statusText?: string
  headers?: [string, string][]
  body?: string
  /** Every non-text body (up to 5 MB), in base64. */
  bodyBase64?: string
  /** A non-text response; without `bodyBase64` it was too large to be returned. */
  binary?: boolean
  /** From `Content-Disposition`. */
  fileName?: string
  contentType?: string
  sizeBytes: number
  durationMs: number
  truncated?: boolean
  request: { method: string; url: string; headers: [string, string][]; body?: string }
  error?: string
}

// ── Scripts ──────────────────────────────────────────

export type ScriptRequest = { method: string; url: string; headers: Record<string, string>; body: unknown }

export type ScriptResponse = {
  status: number
  statusText: string
  headers: Record<string, string>
  /** `null` for a binary response: see `bodyBase64`. */
  body: unknown
  responseTime: number
  /** The binary body in base64 (when it was returned). */
  bodyBase64?: string
  /** The body size in bytes. */
  size?: number
}

export type TestResult = { name: string; passed: boolean; error?: string }

// ── Defaults and normalization ───────────────────────

export const HTTP_METHODS = ['GET', 'POST', 'PUT', 'PATCH', 'DELETE', 'HEAD', 'OPTIONS'] as const

export function defaultRequestSpec(): ApiRequestSpec {
  return {
    method: 'GET',
    url: '',
    params: [],
    headers: [],
    body: { mode: 'none' },
    auth: { type: 'inherit' },
    vars: { pre: [], post: [] },
    asserts: [],
    script: { pre: '', post: '' },
    tests: '',
    docs: '',
    settings: {},
  }
}

export function defaultScopeSpec(kind: 'collection' | 'folder'): ApiScopeSpec {
  return {
    headers: [],
    auth: kind === 'collection' ? { type: 'none' } : { type: 'inherit' },
    vars: [],
    script: { pre: '', post: '' },
    tests: '',
    docs: '',
  }
}

function isRecord(x: unknown): x is Record<string, unknown> {
  return typeof x === 'object' && x !== null && !Array.isArray(x)
}

function str(x: unknown, fallback = ''): string {
  if (typeof x === 'string') return x
  if (typeof x === 'number' || typeof x === 'boolean') return String(x)
  return fallback
}

function bool(x: unknown, fallback: boolean): boolean {
  return typeof x === 'boolean' ? x : fallback
}

function arr(x: unknown): unknown[] {
  return Array.isArray(x) ? x : []
}

export function normalizeKV(x: unknown): KV | null {
  if (!isRecord(x)) return null
  const kv: KV = { name: str(x.name ?? x.key), value: str(x.value), enabled: bool(x.enabled, true) }
  if (typeof x.description === 'string' && x.description) kv.description = x.description
  return kv
}

function kvList(x: unknown): KV[] {
  return arr(x).map(normalizeKV).filter((k): k is KV => k !== null)
}

export function normalizeAuth(x: unknown, fallback: ApiAuth = { type: 'inherit' }): ApiAuth {
  if (!isRecord(x)) return fallback
  switch (x.type) {
    case 'inherit': return { type: 'inherit' }
    case 'none': return { type: 'none' }
    case 'bearer': return { type: 'bearer', token: str(x.token) }
    case 'basic': return { type: 'basic', username: str(x.username), password: str(x.password) }
    case 'apikey': return { type: 'apikey', key: str(x.key), value: str(x.value), in: x.in === 'query' ? 'query' : 'header' }
    default: return fallback
  }
}

function normalizeMultipart(x: unknown): MultipartField | null {
  const kv = normalizeKV(x)
  if (!kv || !isRecord(x)) return null
  const field: MultipartField = { ...kv, type: x.type === 'file' ? 'file' : 'text' }
  if (typeof x.fileName === 'string') field.fileName = x.fileName
  if (typeof x.fileBase64 === 'string') field.fileBase64 = x.fileBase64
  if (typeof x.contentType === 'string' && x.contentType) field.contentType = x.contentType
  return field
}

export function normalizeBody(x: unknown): ApiBody {
  if (!isRecord(x)) return { mode: 'none' }
  switch (x.mode) {
    case 'json':
    case 'text':
    case 'xml':
      return { mode: x.mode, content: str(x.content) }
    case 'form':
      return { mode: 'form', fields: kvList(x.fields) }
    case 'multipart':
      return { mode: 'multipart', fields: arr(x.fields).map(normalizeMultipart).filter((f): f is MultipartField => f !== null) }
    case 'graphql':
      return { mode: 'graphql', query: str(x.query), variables: str(x.variables) }
    case 'binary': {
      const body: Extract<ApiBody, { mode: 'binary' }> = { mode: 'binary' }
      if (typeof x.fileName === 'string' && x.fileName) body.fileName = x.fileName
      if (typeof x.fileBase64 === 'string' && x.fileBase64) body.fileBase64 = x.fileBase64
      if (typeof x.contentType === 'string' && x.contentType) body.contentType = x.contentType
      return body
    }
    default:
      return { mode: 'none' }
  }
}

function varRules(x: unknown): ApiVarRule[] {
  return arr(x)
    .filter(isRecord)
    .map((v) => ({ name: str(v.name), value: str(v.value), enabled: bool(v.enabled, true) }))
}

function normalizeAssert(x: unknown): ApiAssert | null {
  if (!isRecord(x)) return null
  if (!ASSERT_OPS.includes(x.op as AssertOp)) return null
  return { expr: str(x.expr), op: x.op as AssertOp, value: str(x.value), enabled: bool(x.enabled, true) }
}

function scripts(x: unknown): { pre: string; post: string } {
  return isRecord(x) ? { pre: str(x.pre), post: str(x.post) } : { pre: '', post: '' }
}

/** Fills the missing fields of a request spec with their defaults (lenient, never throws). */
export function normalizeRequestSpec(x: unknown): ApiRequestSpec {
  const spec = defaultRequestSpec()
  if (!isRecord(x)) return spec
  spec.method = (str(x.method).trim() || 'GET').toUpperCase()
  spec.url = str(x.url)
  spec.params = kvList(x.params)
  spec.headers = kvList(x.headers)
  spec.body = normalizeBody(x.body)
  spec.auth = normalizeAuth(x.auth)
  if (isRecord(x.vars)) spec.vars = { pre: varRules(x.vars.pre), post: varRules(x.vars.post) }
  spec.asserts = arr(x.asserts).map(normalizeAssert).filter((a): a is ApiAssert => a !== null)
  spec.script = scripts(x.script)
  spec.tests = str(x.tests)
  spec.docs = str(x.docs)
  if (isRecord(x.settings)) {
    const t = x.settings.timeoutMs
    if (typeof t === 'number' && Number.isFinite(t) && t > 0) spec.settings.timeoutMs = Math.round(t)
    if (typeof x.settings.followRedirects === 'boolean') spec.settings.followRedirects = x.settings.followRedirects
  }
  const origin = requestOpenApi(x.openapi)
  if (origin) spec.openapi = origin
  return spec
}

function strings(x: unknown): string[] {
  return arr(x).filter((s): s is string => typeof s === 'string')
}

function requestOpenApi(x: unknown): ApiRequestOpenApi | null {
  if (!isRecord(x) || typeof x.key !== 'string' || !x.key.trim()) return null
  const o: ApiRequestOpenApi = { key: x.key }
  if (typeof x.operationId === 'string' && x.operationId) o.operationId = x.operationId
  if (Array.isArray(x.params)) o.params = strings(x.params)
  if (Array.isArray(x.headers)) o.headers = strings(x.headers)
  if (typeof x.docsHash === 'string' && x.docsHash) o.docsHash = x.docsHash
  if (typeof x.bodyHash === 'string' && x.bodyHash) o.bodyHash = x.bodyHash
  return o
}

function collectionOpenApi(x: unknown): ApiCollectionOpenApi | null {
  if (!isRecord(x)) return null
  const o: ApiCollectionOpenApi = {}
  if (typeof x.url === 'string' && x.url) o.url = x.url
  if (typeof x.fileName === 'string' && x.fileName) o.fileName = x.fileName
  if (typeof x.importedAt === 'string' && x.importedAt) o.importedAt = x.importedAt
  return o.url || o.fileName ? o : null
}

export function normalizeVar(x: unknown): ApiVar | null {
  if (!isRecord(x)) return null
  const v: ApiVar = {
    name: str(x.name ?? x.key),
    value: x.value === null ? null : str(x.value),
    secret: bool(x.secret, false),
    enabled: bool(x.enabled, true),
  }
  if (typeof x.hasValue === 'boolean') v.hasValue = x.hasValue
  return v
}

export function normalizeVars(x: unknown): ApiVar[] {
  return arr(x).map(normalizeVar).filter((v): v is ApiVar => v !== null)
}

/** Same for a collection or folder spec; folder variables are never secret. */
export function normalizeScopeSpec(x: unknown, kind: 'collection' | 'folder'): ApiScopeSpec {
  const spec = defaultScopeSpec(kind)
  if (!isRecord(x)) return spec
  spec.headers = kvList(x.headers)
  spec.auth = normalizeAuth(x.auth, spec.auth)
  spec.vars = normalizeVars(x.vars)
  if (kind === 'folder') spec.vars = spec.vars.map((v) => ({ ...v, secret: false }))
  spec.script = scripts(x.script)
  spec.tests = str(x.tests)
  spec.docs = str(x.docs)
  if (kind === 'collection') {
    const origin = collectionOpenApi(x.openapi)
    if (origin) spec.openapi = origin
  }
  return spec
}
