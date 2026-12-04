// Exports of an API collection to Postman (v2.1) and Bruno (JSON export) documents.

import type { ApiAuth, ApiBody, ApiRequestSpec, ApiScopeSpec, ApiVar, KV } from './types'

/** Any `CollectionDetail`-like object (the response of `GET /api-collections/{id}` fits). */
export type ExportSource = {
  collection: { name: string; baseUrl?: string | null; spec: ApiScopeSpec }
  folders: { id: string; parentId: string | null; name: string; spec: ApiScopeSpec; sortOrder?: number }[]
  requests: { folderId: string | null; name: string; spec: ApiRequestSpec; sortOrder?: number }[]
  environments?: { name: string; variables: ApiVar[] }[]
}

type Json = Record<string, unknown>

function sorted<T extends { name: string; sortOrder?: number }>(items: T[]): T[] {
  return [...items].sort((a, b) => (a.sortOrder ?? 0) - (b.sortOrder ?? 0) || a.name.localeCompare(b.name))
}

/** The collection variables, with the base URL as `baseUrl` unless a variable already has that name. */
function collectionVars(src: ExportSource): ApiVar[] {
  const vars = [...src.collection.spec.vars]
  const base = src.collection.baseUrl
  if (base && !vars.some((v) => v.name === 'baseUrl')) vars.unshift({ name: 'baseUrl', value: base, secret: false, enabled: true })
  return vars
}

function queryString(params: KV[]): string {
  return params
    .filter((p) => p.enabled && p.name)
    .map((p) => (p.value === '' ? p.name : `${p.name}=${p.value}`))
    .join('&')
}

function urlWithQuery(url: string, params: KV[]): string {
  const qs = queryString(params)
  if (!qs) return url
  return url + (url.includes('?') ? '&' : '?') + qs
}

// ═══ Postman v2.1 ══════════════════════════════════

function pmAuth(auth: ApiAuth): Json | undefined {
  const kv = (o: Record<string, string>) => Object.entries(o).map(([key, value]) => ({ key, value, type: 'string' }))
  switch (auth.type) {
    case 'none': return { type: 'noauth' }
    case 'bearer': return { type: 'bearer', bearer: kv({ token: auth.token }) }
    case 'basic': return { type: 'basic', basic: kv({ username: auth.username, password: auth.password }) }
    case 'apikey': return { type: 'apikey', apikey: kv({ key: auth.key, value: auth.value, in: auth.in }) }
    default: return undefined
  }
}

function pmEvents(pre: string, post: string[]): Json[] | undefined {
  const events: Json[] = []
  if (pre.trim()) events.push({ listen: 'prerequest', script: { type: 'text/javascript', exec: pre.split('\n') } })
  const test = post.filter((s) => s.trim()).join('\n\n')
  if (test) events.push({ listen: 'test', script: { type: 'text/javascript', exec: test.split('\n') } })
  return events.length ? events : undefined
}

function pmKV(list: KV[]): Json[] {
  return list.map((h) => {
    const o: Json = { key: h.name, value: h.value }
    if (!h.enabled) o.disabled = true
    if (h.description) o.description = h.description
    return o
  })
}

function pmUrl(spec: ApiRequestSpec): Json {
  const raw = urlWithQuery(spec.url, spec.params)
  const url: Json = { raw }
  const m = /^(?:([a-z][a-z0-9+.-]*):\/\/)?([^/?#]*)(\/[^?#]*)?/i.exec(spec.url)
  if (m) {
    if (m[1]) url.protocol = m[1]
    if (m[2]) url.host = m[2].split('.')
    if (m[3]) url.path = m[3].split('/').filter(Boolean)
  }
  if (spec.params.length) url.query = pmKV(spec.params)
  return url
}

function pmBody(body: ApiBody): Json | undefined {
  switch (body.mode) {
    case 'json': case 'xml': case 'text':
      return { mode: 'raw', raw: body.content, options: { raw: { language: body.mode } } }
    case 'form':
      return { mode: 'urlencoded', urlencoded: pmKV(body.fields) }
    case 'multipart':
      return {
        mode: 'formdata',
        formdata: body.fields.map((f) => {
          const o: Json = f.type === 'file' ? { key: f.name, type: 'file', src: f.fileName ?? '' } : { key: f.name, value: f.value, type: 'text' }
          if (!f.enabled) o.disabled = true
          if (f.contentType) o.contentType = f.contentType
          return o
        }),
      }
    case 'graphql':
      return { mode: 'graphql', graphql: { query: body.query, variables: body.variables } }
    case 'binary':
      return { mode: 'file', file: { src: body.fileName ?? '' } }
    default:
      return undefined
  }
}

function pmRequestItem(r: ExportSource['requests'][number]): Json {
  const s = r.spec
  const request: Json = { method: s.method, header: pmKV(s.headers), url: pmUrl(s) }
  const body = pmBody(s.body)
  if (body) request.body = body
  const auth = pmAuth(s.auth)
  if (auth) request.auth = auth
  if (s.docs) request.description = s.docs
  const item: Json = { name: r.name, request }
  const event = pmEvents(s.script.pre, [s.script.post, s.tests])
  if (event) item.event = event
  return item
}

function pmScope(target: Json, spec: ApiScopeSpec, withVars: boolean, vars: ApiVar[]) {
  const auth = pmAuth(spec.auth)
  if (auth) target.auth = auth
  const event = pmEvents(spec.script.pre, [spec.script.post, spec.tests])
  if (event) target.event = event
  if (withVars && vars.length) {
    target.variable = vars.map((v) => {
      const o: Json = { key: v.name, value: v.value ?? '', type: v.secret ? 'secret' : 'string' }
      if (!v.enabled) o.disabled = true
      return o
    })
  }
}

/** A Postman v2.1 collection (environments are not part of it: see `toPostmanEnvironment`). */
export function toPostman(data: ExportSource): Json {
  const children = (parentId: string | null): Json[] => [
    ...sorted(data.folders.filter((f) => f.parentId === parentId)).map((f) => {
      const item: Json = { name: f.name, item: children(f.id) }
      if (f.spec.docs) item.description = f.spec.docs
      pmScope(item, f.spec, true, f.spec.vars)
      return item
    }),
    ...sorted(data.requests.filter((r) => r.folderId === parentId)).map(pmRequestItem),
  ]
  const info: Json = { name: data.collection.name, schema: 'https://schema.getpostman.com/json/collection/v2.1.0/collection.json' }
  if (data.collection.spec.docs) info.description = data.collection.spec.docs
  const out: Json = { info, item: children(null) }
  pmScope(out, data.collection.spec, true, collectionVars(data))
  return out
}

export function toPostmanEnvironment(env: { name: string; variables: ApiVar[] }): Json {
  return {
    name: env.name,
    values: env.variables.map((v) => ({ key: v.name, value: v.value ?? '', enabled: v.enabled, type: v.secret ? 'secret' : 'default' })),
    _postman_variable_scope: 'environment',
  }
}

// ═══ Bruno JSON ════════════════════════════════════

function bruAuth(auth: ApiAuth): Json {
  switch (auth.type) {
    case 'bearer': return { mode: 'bearer', bearer: { token: auth.token } }
    case 'basic': return { mode: 'basic', basic: { username: auth.username, password: auth.password } }
    case 'apikey': return { mode: 'apikey', apikey: { key: auth.key, value: auth.value, placement: auth.in === 'query' ? 'queryparams' : 'header' } }
    default: return { mode: auth.type }
  }
}

function bruKV(list: KV[]): Json[] {
  return list.map((h) => ({ name: h.name, value: h.value, enabled: h.enabled }))
}

function bruBody(body: ApiBody): Json {
  const out: Json = { mode: 'none', json: null, text: null, xml: null, formUrlEncoded: [], multipartForm: [], graphql: null }
  switch (body.mode) {
    case 'json': out.mode = 'json'; out.json = body.content; break
    case 'text': out.mode = 'text'; out.text = body.content; break
    case 'xml': out.mode = 'xml'; out.xml = body.content; break
    case 'form': out.mode = 'formUrlEncoded'; out.formUrlEncoded = bruKV(body.fields); break
    case 'multipart':
      out.mode = 'multipartForm'
      out.multipartForm = body.fields.map((f) => ({
        name: f.name,
        value: f.type === 'file' ? [f.fileName ?? ''] : f.value,
        type: f.type,
        enabled: f.enabled,
        contentType: f.contentType ?? '',
      }))
      break
    case 'graphql': out.mode = 'graphql'; out.graphql = { query: body.query, variables: body.variables }; break
    case 'binary':
      out.mode = 'file'
      out.file = body.fileName ? [{ filePath: body.fileName, contentType: body.contentType ?? '', selected: true }] : []
      break
    default: break
  }
  return out
}

function bruRoot(spec: ApiScopeSpec, vars: ApiVar[], meta?: Json): Json {
  const root: Json = {
    request: {
      headers: bruKV(spec.headers),
      auth: bruAuth(spec.auth),
      script: { req: spec.script.pre, res: spec.script.post },
      vars: { req: vars.map((v) => ({ name: v.name, value: v.value ?? '', enabled: v.enabled })) },
      tests: spec.tests,
    },
    docs: spec.docs,
  }
  if (meta) root.meta = meta
  return root
}

function bruRequestItem(r: ExportSource['requests'][number], seq: number): Json {
  const s = r.spec
  const settings: Json = { encodeUrl: true }
  if (s.settings.timeoutMs) settings.timeout = s.settings.timeoutMs
  if (s.settings.followRedirects !== undefined) settings.followRedirects = s.settings.followRedirects
  return {
    type: s.body.mode === 'graphql' ? 'graphql-request' : 'http-request',
    name: r.name,
    seq,
    request: {
      url: urlWithQuery(s.url, s.params),
      method: s.method,
      headers: bruKV(s.headers),
      params: s.params.map((p) => ({ name: p.name, value: p.value, enabled: p.enabled, type: 'query' })),
      body: bruBody(s.body),
      auth: bruAuth(s.auth),
      script: { req: s.script.pre, res: s.script.post },
      vars: { req: bruKV(s.vars.pre), res: bruKV(s.vars.post) },
      assertions: s.asserts.map((a) => ({ name: a.expr, value: `${a.op} ${a.value}`.trim(), enabled: a.enabled })),
      tests: s.tests,
      docs: s.docs,
    },
    settings,
  }
}

/** A Bruno collection export (the JSON its "Import collection › Bruno" reads). */
export function toBrunoJson(data: ExportSource): Json {
  const children = (parentId: string | null): Json[] => {
    const folders = sorted(data.folders.filter((f) => f.parentId === parentId))
    const requests = sorted(data.requests.filter((r) => r.folderId === parentId))
    return [
      ...folders.map((f, i) => ({
        type: 'folder',
        name: f.name,
        seq: i + 1,
        items: children(f.id),
        root: bruRoot(f.spec, f.spec.vars, { name: f.name, seq: i + 1 }),
      })),
      ...requests.map((r, i) => bruRequestItem(r, i + 1)),
    ]
  }
  const name = data.collection.name
  return {
    version: '1',
    name,
    items: children(null),
    environments: (data.environments ?? []).map((e) => ({
      name: e.name,
      variables: e.variables.map((v) => ({ name: v.name, value: v.secret ? '' : (v.value ?? ''), enabled: v.enabled, secret: v.secret, type: 'text' })),
    })),
    root: bruRoot(data.collection.spec, collectionVars(data)),
    brunoConfig: { version: '1', name, type: 'collection', ignore: ['node_modules', '.git'] },
  }
}
