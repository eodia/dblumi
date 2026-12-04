// Export of an API collection to an OpenAPI 3.0 document (JSON or YAML).

import { stringify as toYaml } from 'yaml'
import type { ExportSource } from './export'
import type { ApiAuth, ApiBody, ApiScopeSpec, KV } from './types'

type Json = Record<string, unknown>

const VAR = /\{\{\s*([^{}]+?)\s*\}\}/g
const TEMPLATE_ONLY = /^(\s*\{\{[^{}]+\}\}\s*)+$/

/** A value that may hold a secret is shown only as a `{{variable}}` template; anything else is masked. */
export function isSensitiveName(name: string): boolean {
  return /auth|token|secret|password|passwd|api[-_]?key|cookie|session|signature/i.test(name)
}

export function safeValue(name: string, value: string): string {
  if (!value || !isSensitiveName(name) || TEMPLATE_ONLY.test(value)) return value
  return '••••••'
}

/** A JSON schema (OpenAPI 3.0 flavor) describing an example value. */
export function inferSchema(value: unknown): Json {
  if (value === null || value === undefined) return { nullable: true }
  if (typeof value === 'boolean') return { type: 'boolean' }
  if (typeof value === 'number') return { type: Number.isInteger(value) ? 'integer' : 'number' }
  if (typeof value === 'string') {
    if (/^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}/.test(value)) return { type: 'string', format: 'date-time' }
    if (/^\d{4}-\d{2}-\d{2}$/.test(value)) return { type: 'string', format: 'date' }
    if (/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i.test(value)) return { type: 'string', format: 'uuid' }
    if (/^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(value)) return { type: 'string', format: 'email' }
    return { type: 'string' }
  }
  if (Array.isArray(value)) return { type: 'array', items: value.length ? inferSchema(value[0]) : {} }
  if (typeof value === 'object') {
    const properties: Json = {}
    for (const [k, v] of Object.entries(value as Json)) properties[k] = inferSchema(v)
    return { type: 'object', properties }
  }
  return {}
}

/** A JSON body, `{{variables}}` outside strings read as `null` (they are not JSON). */
export function parseJsonExample(content: string): { ok: true; value: unknown } | { ok: false } {
  if (!content.trim()) return { ok: false }
  const attempt = (s: string) => {
    try {
      return { ok: true as const, value: JSON.parse(s) as unknown }
    } catch {
      return null
    }
  }
  return attempt(content) ?? attempt(content.replace(/(^|[:[,\s])\{\{[^{}]+\}\}(?=\s*[,}\]])/g, '$1null')) ?? { ok: false }
}

type Split = { server: string | null; serverVars: Json; path: string; query: KV[] }

/** `{{baseUrl}}/pets/:id?x=1` → its server (`{baseUrl}` and its default), the path `/pets/{id}` and the query. */
export function splitUrl(url: string, varValue: (name: string) => string | undefined): Split {
  let rest = url.trim()
  const query: KV[] = []
  const q = rest.indexOf('?')
  if (q >= 0) {
    for (const part of rest.slice(q + 1).split('&').filter(Boolean)) {
      const [name = '', ...value] = part.split('=')
      query.push({ name: decodeSafe(name), value: decodeSafe(value.join('=')), enabled: true })
    }
    rest = rest.slice(0, q)
  }
  rest = rest.split('#')[0] ?? ''
  let server: string | null = null
  const serverVars: Json = {}
  const lead = /^\{\{\s*([^{}]+?)\s*\}\}/.exec(rest)
  if (lead?.[1]) {
    const name = lead[1]
    const value = varValue(name)
    if (value && /^https?:\/\//i.test(value) && !value.includes('{{')) server = value.replace(/\/$/, '')
    else {
      server = `{${name}}`
      serverVars[name] = { default: value && !value.includes('{{') ? value : '' }
    }
    rest = rest.slice(lead[0].length)
  } else {
    const m = /^([a-z][a-z0-9+.-]*:\/\/[^/]*)(.*)$/i.exec(rest)
    if (m) {
      server = m[1] ?? null
      rest = m[2] ?? ''
    }
  }
  let path = rest.replace(VAR, (_, n: string) => `{${n.trim()}}`).replace(/(^|\/):([A-Za-z_][\w-]*)/g, '$1{$2}')
  if (!path.startsWith('/')) path = `/${path}`
  return { server, serverVars, path: path.length > 1 ? path.replace(/\/$/, '') : path, query }
}

function decodeSafe(s: string): string {
  try {
    return decodeURIComponent(s.replace(/\+/g, ' '))
  } catch {
    return s
  }
}

function slug(s: string): string {
  const parts = s.normalize('NFD').replace(/[\u0300-\u036f]/g, '').split(/[^A-Za-z0-9]+/).filter(Boolean)
  return parts.map((p, i) => (i === 0 ? p.charAt(0).toLowerCase() + p.slice(1) : p.charAt(0).toUpperCase() + p.slice(1))).join('') || 'operation'
}

function schemeOf(auth: ApiAuth): { name: string; scheme: Json } | null {
  switch (auth.type) {
    case 'bearer': return { name: 'bearerAuth', scheme: { type: 'http', scheme: 'bearer' } }
    case 'basic': return { name: 'basicAuth', scheme: { type: 'http', scheme: 'basic' } }
    case 'apikey': {
      const n = auth.key || 'X-API-Key'
      return { name: `apiKey_${n.replace(/[^\w.-]/g, '_')}`, scheme: { type: 'apiKey', in: auth.in, name: n } }
    }
    default: return null
  }
}

const SKIPPED_HEADERS = new Set(['content-type', 'authorization', 'accept', 'content-length', 'host', 'user-agent'])

function requestBody(body: ApiBody): Json | undefined {
  const content = (type: string, media: Json): Json => ({ content: { [type]: media } })
  switch (body.mode) {
    case 'json': {
      const parsed = parseJsonExample(body.content)
      return parsed.ok
        ? content('application/json', { schema: inferSchema(parsed.value), example: parsed.value })
        : body.content.trim() ? content('application/json', { schema: { type: 'object' }, example: body.content }) : undefined
    }
    case 'xml': return content('application/xml', { schema: { type: 'string' }, example: body.content })
    case 'text': return content('text/plain', { schema: { type: 'string' }, example: body.content })
    case 'form': {
      const properties: Json = {}
      const example: Json = {}
      for (const f of body.fields.filter((f) => f.name)) {
        properties[f.name] = { type: 'string', ...(f.description ? { description: f.description } : {}) }
        example[f.name] = safeValue(f.name, f.value)
      }
      return content('application/x-www-form-urlencoded', { schema: { type: 'object', properties }, example })
    }
    case 'multipart': {
      const properties: Json = {}
      for (const f of body.fields.filter((f) => f.name)) {
        properties[f.name] = f.type === 'file' ? { type: 'string', format: 'binary' } : { type: 'string', example: safeValue(f.name, f.value) }
      }
      return content('multipart/form-data', { schema: { type: 'object', properties } })
    }
    case 'graphql': {
      const vars = parseJsonExample(body.variables)
      return content('application/json', {
        schema: { type: 'object', properties: { query: { type: 'string' }, variables: { type: 'object' } } },
        example: { query: body.query, variables: vars.ok ? vars.value : {} },
      })
    }
    case 'binary': return content(body.contentType || 'application/octet-stream', { schema: { type: 'string', format: 'binary' } })
    default: return undefined
  }
}

function effectiveAuth(own: ApiAuth, chain: ApiScopeSpec[]): ApiAuth {
  if (own.type !== 'inherit') return own
  for (const s of chain) if (s.auth.type !== 'inherit') return s.auth
  return { type: 'inherit' }
}

/** An OpenAPI 3.0.3 document describing the collection (secret variable values never appear). */
export function toOpenApi(data: ExportSource): Json {
  const vars = new Map<string, string>()
  for (const v of data.collection.spec.vars) if (v.enabled && !v.secret && v.value) vars.set(v.name, v.value)
  if (data.collection.baseUrl && !vars.has('baseUrl')) vars.set('baseUrl', data.collection.baseUrl)
  const varValue = (n: string) => vars.get(n)

  const folders = new Map(data.folders.map((f) => [f.id, f]))
  const chainOf = (folderId: string | null) => {
    const out: typeof data.folders = []
    let cur = folderId ? folders.get(folderId) : undefined
    for (let i = 0; cur && i < 50; i++) {
      out.push(cur)
      cur = cur.parentId ? folders.get(cur.parentId) : undefined
    }
    return out
  }

  const servers: Json[] = []
  const serverKey = (s: { url: string; variables?: Json }) => s.url
  const securitySchemes: Json = {}
  const tags: Json[] = []
  const paths: Record<string, Json> = {}
  const operationIds = new Set<string>()

  const collectionScheme = schemeOf(data.collection.spec.auth)
  if (collectionScheme) securitySchemes[collectionScheme.name] = collectionScheme.scheme

  const sortedRequests = [...data.requests].sort((a, b) => (a.sortOrder ?? 0) - (b.sortOrder ?? 0) || a.name.localeCompare(b.name))
  for (const r of sortedRequests) {
    const s = r.spec
    const split = splitUrl(s.url, varValue)
    let opServer: Json | null = null
    if (split.server) {
      const srv: Json = { url: split.server }
      if (Object.keys(split.serverVars).length) srv.variables = split.serverVars
      if (!servers.some((x) => serverKey(x as { url: string }) === split.server)) servers.push(srv)
      if (serverKey(servers[0] as { url: string }) !== split.server) opServer = srv
    }

    const chain = chainOf(r.folderId)
    const op: Json = { summary: r.name }
    if (chain.length) {
      const tag = chain.map((f) => f.name).reverse().join(' / ')
      op.tags = [tag]
      if (!tags.some((t) => t.name === tag)) {
        const t: Json = { name: tag }
        if (chain[0]?.spec.docs) t.description = chain[0].spec.docs
        tags.push(t)
      }
    }
    if (s.docs) op.description = s.docs
    let opId = s.openapi?.operationId || slug(r.name)
    for (let i = 2; operationIds.has(opId); i++) opId = `${s.openapi?.operationId || slug(r.name)}${i}`
    operationIds.add(opId)
    op.operationId = opId

    const parameters: Json[] = []
    for (const m of split.path.matchAll(/\{([^{}]+)\}/g)) {
      const name = m[1] ?? ''
      if (parameters.some((p) => p.name === name)) continue
      const p: Json = { name, in: 'path', required: true, schema: { type: 'string' } }
      const example = s.vars.pre.find((v) => v.name === name)?.value ?? vars.get(name)
      if (example && !example.includes('{{')) p.example = safeValue(name, example)
      parameters.push(p)
    }
    for (const q of [...split.query, ...s.params].filter((q) => q.name)) {
      if (parameters.some((p) => p.in === 'query' && p.name === q.name)) continue
      const p: Json = { name: q.name, in: 'query', required: false, schema: { type: 'string' } }
      if (q.description) p.description = q.description
      if (q.value) p.example = safeValue(q.name, q.value)
      parameters.push(p)
    }
    for (const h of s.headers.filter((h) => h.name && !SKIPPED_HEADERS.has(h.name.toLowerCase()))) {
      const p: Json = { name: h.name, in: 'header', required: h.enabled, schema: { type: 'string' } }
      if (h.description) p.description = h.description
      if (h.value) p.example = safeValue(h.name, h.value)
      parameters.push(p)
    }
    if (parameters.length) op.parameters = parameters

    const body = requestBody(s.body)
    if (body && !['GET', 'HEAD'].includes(s.method)) op.requestBody = body
    op.responses = { '200': { description: 'OK' } }

    if (s.auth.type === 'none') op.security = []
    else {
      const auth = effectiveAuth(s.auth, chain.map((f) => f.spec))
      const scheme = schemeOf(auth)
      if (auth.type === 'none') op.security = []
      else if (scheme && scheme.name !== collectionScheme?.name) {
        securitySchemes[scheme.name] = scheme.scheme
        op.security = [{ [scheme.name]: [] }]
      }
    }
    if (opServer) op.servers = [opServer]

    const item = (paths[split.path] ??= {})
    let method = s.method.toLowerCase()
    if (!['get', 'post', 'put', 'patch', 'delete', 'head', 'options', 'trace'].includes(method)) method = 'get'
    if (item[method]) {
      // Two requests on the same operation: the first one describes it.
      continue
    }
    item[method] = op
  }

  const info: Json = { title: data.collection.name || 'API', version: '1.0.0' }
  if (data.collection.spec.docs) info.description = data.collection.spec.docs
  const doc: Json = { openapi: '3.0.3', info }
  if (servers.length) doc.servers = servers
  if (tags.length) doc.tags = tags
  doc.paths = paths
  if (Object.keys(securitySchemes).length) doc.components = { securitySchemes }
  if (collectionScheme) doc.security = [{ [collectionScheme.name]: [] }]
  return doc
}

export function toOpenApiYaml(data: ExportSource): string {
  return toYaml(toOpenApi(data), { lineWidth: 0 })
}
