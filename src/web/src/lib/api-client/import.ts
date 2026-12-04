// Imports of API collections from Postman, OpenAPI/Swagger, Bruno (JSON export or .bru folder),
// Insomnia and cURL into one normalized bundle (the body of `POST /api-collections/{id}/import`).

import { parse as parseYaml } from 'yaml'
import { parseCurl } from './curl'
import { openApiOrigin } from './openapi-sync'
import {
  defaultRequestSpec,
  defaultScopeSpec,
  type ApiAssert,
  type ApiAuth,
  type ApiBody,
  type ApiRequestSpec,
  type ApiScopeSpec,
  type ApiVar,
  type ApiVarRule,
  type AssertOp,
  type KV,
  type MultipartField,
} from './types'

export type ImportFolder = { ref: string; parentRef: string | null; name: string; spec?: ApiScopeSpec }
export type ImportRequest = { name: string; folderRef: string | null; spec: ApiRequestSpec }
export type ImportEnvironment = { name: string; variables: ApiVar[] }

export type ImportBundle = {
  name?: string
  baseUrl?: string
  spec?: ApiScopeSpec
  folders: ImportFolder[]
  requests: ImportRequest[]
  environments: ImportEnvironment[]
}

export type ImportFile = { path: string; content: string }

type Rec = Record<string, unknown>

function isRec(x: unknown): x is Rec {
  return typeof x === 'object' && x !== null && !Array.isArray(x)
}

function str(x: unknown): string {
  if (typeof x === 'string') return x
  if (typeof x === 'number' || typeof x === 'boolean') return String(x)
  return ''
}

function arr(x: unknown): unknown[] {
  return Array.isArray(x) ? x : []
}

function recs(x: unknown): Rec[] {
  return arr(x).filter(isRec)
}

function rec(x: unknown): Rec {
  return isRec(x) ? x : {}
}

function cleanName(name: string, fallback: string): string {
  const n = name.replace(/\s+/g, ' ').trim()
  return (n || fallback).slice(0, 200)
}

function basename(path: string): string {
  return path.split(/[\\/]/).pop() ?? path
}

function looksLikeJson(s: string): boolean {
  const t = s.trim()
  if (!/^[[{]/.test(t)) return false
  try {
    JSON.parse(t)
    return true
  } catch {
    return false
  }
}

function emptyBundle(): ImportBundle {
  return { folders: [], requests: [], environments: [] }
}

function hasScopeContent(spec: ApiScopeSpec, kind: 'collection' | 'folder'): boolean {
  const d = defaultScopeSpec(kind)
  return (
    spec.headers.length > 0 || spec.vars.length > 0 || spec.auth.type !== d.auth.type || !!spec.script.pre ||
    !!spec.script.post || !!spec.tests || !!spec.docs
  )
}

// ═══ Postman ═══════════════════════════════════════

/** Best-effort rewrite of the common `pm.*` calls into their Bruno-like equivalents. */
export function convertPostmanScript(code: string): string {
  return code
    .replace(/\bpm\.environment\.get\(/g, 'bru.getEnvVar(')
    .replace(/\bpm\.environment\.set\(/g, 'bru.setEnvVar(')
    .replace(/\bpm\.(?:collectionVariables|variables|globals)\.get\(/g, 'bru.getVar(')
    .replace(/\bpm\.(?:collectionVariables|variables|globals)\.set\(/g, 'bru.setVar(')
    .replace(/\bpm\.response\.to\.have\.status\(([^()]*)\)/g, 'expect(res.status).to.equal($1)')
    .replace(/\bpm\.test\(/g, 'test(')
    .replace(/\bpm\.expect\(/g, 'expect(')
    .replace(/\bpm\.response\.json\(\)/g, 'res.getBody()')
    .replace(/\bpm\.response\.code\b/g, 'res.status')
    .replace(/\bpm\.response\.responseTime\b/g, 'res.responseTime')
    .replace(/\bpm\.response\.headers\.get\(/g, 'res.getHeader(')
}

function pmScript(x: unknown): string {
  const s = rec(rec(x).script).exec
  return Array.isArray(s) ? s.map(str).join('\n') : str(s)
}

function pmEvents(events: unknown): { pre: string; test: string } {
  let pre = ''
  let test = ''
  for (const e of recs(events)) {
    if (e.disabled === true) continue
    const code = pmScript(e).trim()
    if (!code) continue
    if (e.listen === 'prerequest') pre = pre ? `${pre}\n${code}` : code
    else if (e.listen === 'test') test = test ? `${test}\n${code}` : code
  }
  return { pre: convertPostmanScript(pre), test: convertPostmanScript(test) }
}

function pmDescription(x: unknown): string {
  if (typeof x === 'string') return x
  return str(rec(x).content)
}

function pmAuthParam(params: unknown, key: string): string {
  if (Array.isArray(params)) {
    const p = recs(params).find((p) => p.key === key)
    return p ? str(p.value) : ''
  }
  return str(rec(params)[key])
}

function pmAuth(a: unknown, fallback: ApiAuth): ApiAuth {
  if (!isRec(a)) return fallback
  switch (a.type) {
    case 'noauth': return { type: 'none' }
    case 'bearer': return { type: 'bearer', token: pmAuthParam(a.bearer, 'token') }
    case 'basic': return { type: 'basic', username: pmAuthParam(a.basic, 'username'), password: pmAuthParam(a.basic, 'password') }
    case 'apikey':
      return {
        type: 'apikey',
        key: pmAuthParam(a.apikey, 'key'),
        value: pmAuthParam(a.apikey, 'value'),
        in: pmAuthParam(a.apikey, 'in') === 'query' ? 'query' : 'header',
      }
    default: return { type: 'none' }
  }
}

function pmVars(x: unknown, allowSecret: boolean): ApiVar[] {
  return recs(x)
    .filter((v) => str(v.key ?? v.name))
    .map((v) => ({
      name: str(v.key ?? v.name),
      value: str(v.value ?? v.currentValue ?? v.initialValue),
      secret: allowSecret && v.type === 'secret',
      enabled: v.disabled !== true && v.enabled !== false,
    }))
}

function safeDecode(s: string): string {
  try {
    return decodeURIComponent(s)
  } catch {
    return s
  }
}

function pmUrl(u: unknown): { url: string; params: KV[]; pathVars: ApiVarRule[] } {
  if (typeof u === 'string') return { url: u, params: [], pathVars: [] }
  if (!isRec(u)) return { url: '', params: [], pathVars: [] }
  let url = str(u.raw)
  if (!url) {
    const host = Array.isArray(u.host) ? u.host.map(str).join('.') : str(u.host)
    const path = Array.isArray(u.path) ? u.path.map((p) => (isRec(p) ? str(p.value) : str(p))).join('/') : str(u.path)
    const protocol = str(u.protocol)
    url = (protocol ? `${protocol}://` : '') + host + (u.port ? `:${str(u.port)}` : '') + (path ? `/${path.replace(/^\//, '')}` : '')
  }
  const query = recs(u.query)
  let params: KV[] = []
  if (query.length > 0) {
    url = url.replace(/\?[^#]*/, '')
    params = query.map((q) => {
      const kv: KV = { name: safeDecode(str(q.key)), value: safeDecode(str(q.value)), enabled: q.disabled !== true }
      const d = pmDescription(q.description)
      if (d) kv.description = d
      return kv
    })
  }
  const pathVars: ApiVarRule[] = []
  for (const v of recs(u.variable)) {
    const key = str(v.key)
    if (!key) continue
    const re = new RegExp(`/:${key.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')}(?=[/?#]|$)`, 'g')
    if (!re.test(url)) continue
    url = url.replace(re, `/{{${key}}}`)
    if (str(v.value)) pathVars.push({ name: key, value: str(v.value), enabled: true })
  }
  return { url, params, pathVars }
}

function pmHeaders(h: unknown): KV[] {
  if (typeof h === 'string') {
    return h
      .split('\n')
      .map((l) => l.trim())
      .filter((l) => l.includes(':'))
      .map((l) => {
        const disabled = l.startsWith('//')
        const line = disabled ? l.slice(2) : l
        const i = line.indexOf(':')
        return { name: line.slice(0, i).trim(), value: line.slice(i + 1).trim(), enabled: !disabled }
      })
  }
  return recs(h)
    .filter((x) => str(x.key))
    .map((x) => {
      const kv: KV = { name: str(x.key), value: str(x.value), enabled: x.disabled !== true }
      const d = pmDescription(x.description)
      if (d) kv.description = d
      return kv
    })
}

function pmBody(b: unknown): ApiBody {
  if (!isRec(b)) return { mode: 'none' }
  switch (b.mode) {
    case 'raw': {
      const content = str(b.raw)
      if (!content) return { mode: 'none' }
      const lang = str(rec(rec(b.options).raw).language).toLowerCase()
      if (lang === 'json') return { mode: 'json', content }
      if (lang === 'xml') return { mode: 'xml', content }
      if (lang) return { mode: 'text', content }
      return looksLikeJson(content) ? { mode: 'json', content } : content.trim().startsWith('<') ? { mode: 'xml', content } : { mode: 'text', content }
    }
    case 'urlencoded':
      return {
        mode: 'form',
        fields: recs(b.urlencoded).filter((f) => str(f.key)).map((f) => ({ name: str(f.key), value: str(f.value), enabled: f.disabled !== true })),
      }
    case 'formdata':
      return {
        mode: 'multipart',
        fields: recs(b.formdata)
          .filter((f) => str(f.key))
          .map((f) => {
            const isFile = f.type === 'file'
            const field: MultipartField = { name: str(f.key), value: isFile ? '' : str(f.value), enabled: f.disabled !== true, type: isFile ? 'file' : 'text' }
            if (isFile) {
              const src = Array.isArray(f.src) ? str(f.src[0]) : str(f.src)
              if (src) field.fileName = basename(src)
            }
            if (str(f.contentType)) field.contentType = str(f.contentType)
            return field
          }),
      }
    case 'graphql': {
      const g = rec(b.graphql)
      return { mode: 'graphql', query: str(g.query), variables: typeof g.variables === 'string' ? g.variables : g.variables ? JSON.stringify(g.variables, null, 2) : '' }
    }
    case 'file':
      return binaryBody(str(rec(b.file).src), '')
    default:
      return { mode: 'none' }
  }
}

/** A binary body from a file path: only its name is kept (the file is picked again). */
function binaryBody(path: string, contentType: string): ApiBody {
  const body: Extract<ApiBody, { mode: 'binary' }> = { mode: 'binary' }
  if (path) body.fileName = basename(path)
  if (contentType) body.contentType = contentType
  return body
}

function pmRequest(item: Rec): ApiRequestSpec {
  const spec = defaultRequestSpec()
  const r = item.request
  if (typeof r === 'string') {
    spec.url = r
    return spec
  }
  const req = rec(r)
  spec.method = (str(req.method) || 'GET').toUpperCase()
  const u = pmUrl(req.url)
  spec.url = u.url
  spec.params = u.params
  spec.vars.pre = u.pathVars
  spec.headers = pmHeaders(req.header)
  spec.body = pmBody(req.body)
  spec.auth = pmAuth(req.auth, { type: 'inherit' })
  const ev = pmEvents(item.event)
  spec.script.pre = ev.pre
  spec.tests = ev.test
  spec.docs = pmDescription(req.description ?? item.description)
  return spec
}

function pmScope(x: Rec, kind: 'collection' | 'folder'): ApiScopeSpec {
  const spec = defaultScopeSpec(kind)
  spec.auth = pmAuth(x.auth, spec.auth)
  spec.vars = pmVars(x.variable, kind === 'collection')
  const ev = pmEvents(x.event)
  spec.script.pre = ev.pre
  spec.tests = ev.test
  spec.docs = pmDescription(x.description ?? rec(x.info).description)
  return spec
}

function isPostmanCollection(doc: Rec): boolean {
  const root = isRec(doc.collection) ? doc.collection : doc
  const info = rec(root.info)
  return (typeof info.schema === 'string' && info.schema.includes('getpostman')) || (isRec(root.info) && Array.isArray(root.item))
}

function isPostmanEnvironment(doc: Rec): boolean {
  const root = isRec(doc.environment) ? doc.environment : doc
  return Array.isArray(root.values) && (typeof root._postman_variable_scope === 'string' || typeof root.name === 'string')
}

export function parsePostmanEnvironment(json: unknown): ImportEnvironment {
  const doc = rec(json)
  const root = isRec(doc.environment) ? doc.environment : doc
  return { name: cleanName(str(root.name), 'Environnement'), variables: pmVars(root.values, true) }
}

/** Postman collection v2.0 / v2.1 (also wrapped as `{ collection }` by the Postman API). */
export function parsePostman(json: unknown): ImportBundle {
  if (!isRec(json) || !isPostmanCollection(json)) throw new Error("Ce fichier n'est pas une collection Postman (v2.0 ou v2.1).")
  const root = isRec(json.collection) ? json.collection : json
  const info = rec(root.info)
  const bundle = emptyBundle()
  bundle.name = cleanName(str(info.name), 'Collection Postman')
  bundle.spec = pmScope(root, 'collection')
  const base = bundle.spec.vars.find((v) => v.name === 'baseUrl')
  if (base?.value && /^https?:\/\//i.test(base.value)) bundle.baseUrl = base.value
  let n = 0
  const walk = (items: unknown, parentRef: string | null) => {
    for (const item of recs(items)) {
      if (Array.isArray(item.item)) {
        const ref = `pm${++n}`
        const folder: ImportFolder = { ref, parentRef, name: cleanName(str(item.name), 'Dossier') }
        const spec = pmScope(item, 'folder')
        if (hasScopeContent(spec, 'folder')) folder.spec = spec
        bundle.folders.push(folder)
        walk(item.item, ref)
      } else if (item.request !== undefined) {
        const spec = pmRequest(item)
        bundle.requests.push({ name: cleanName(str(item.name), `${spec.method} ${spec.url}`), folderRef: parentRef, spec })
      }
    }
  }
  walk(root.item, null)
  return bundle
}

// ═══ OpenAPI / Swagger ═════════════════════════════

const OPENAPI_METHODS = ['get', 'post', 'put', 'patch', 'delete', 'head', 'options'] as const

function parseStructured(text: string): unknown {
  const t = text.replace(/^\uFEFF/, '')
  try {
    return JSON.parse(t) as unknown
  } catch {
    // not JSON
  }
  try {
    return parseYaml(t) as unknown
  } catch {
    return undefined
  }
}

function openApiDoc(input: unknown): Rec {
  const doc = typeof input === 'string' ? parseStructured(input) : input
  if (!isRec(doc) || (typeof doc.openapi !== 'string' && typeof doc.swagger !== 'string' && typeof doc.swagger !== 'number')) {
    throw new Error("Ce document n'est pas une spécification OpenAPI 3 ou Swagger 2.")
  }
  return doc
}

/** OpenAPI 3.x or Swagger 2.0, as JSON or YAML text (or an already parsed document). */
export function parseOpenApi(input: unknown): ImportBundle {
  const doc = openApiDoc(input)
  const v2 = doc.swagger !== undefined
  const refCache = new Map<string, unknown>()

  const lookup = (ref: string): unknown => {
    if (refCache.has(ref)) return refCache.get(ref)
    let cur: unknown = doc
    for (const raw of ref.replace(/^#\/?/, '').split('/')) {
      const key = safeDecode(raw).replace(/~1/g, '/').replace(/~0/g, '~')
      cur = isRec(cur) ? cur[key] : Array.isArray(cur) ? cur[Number(key)] : undefined
    }
    refCache.set(ref, cur)
    return cur
  }
  const resolve = (x: unknown, seen: Set<string> = new Set()): unknown => {
    let cur = x
    for (let i = 0; i < 20 && isRec(cur) && typeof cur.$ref === 'string'; i++) {
      const ref = cur.$ref
      if (!ref.startsWith('#') || seen.has(ref)) return undefined
      seen.add(ref)
      cur = lookup(ref)
    }
    return cur
  }

  const sample = (schemaIn: unknown, depth: number, chain: Set<string>): unknown => {
    if (depth > 8) return null
    let schema = schemaIn
    const nextChain = new Set(chain)
    if (isRec(schema) && typeof schema.$ref === 'string') {
      if (chain.has(schema.$ref)) return null
      nextChain.add(schema.$ref)
      schema = resolve(schema)
    }
    if (!isRec(schema)) return null
    if (schema.example !== undefined) return schema.example
    if (Array.isArray(schema.examples) && schema.examples.length > 0) return schema.examples[0]
    if (schema.default !== undefined) return schema.default
    if (Array.isArray(schema.enum) && schema.enum.length > 0) return schema.enum[0]
    if (schema.const !== undefined) return schema.const
    if (Array.isArray(schema.allOf)) {
      const parts = schema.allOf.map((s) => sample(s, depth + 1, nextChain))
      if (parts.every((p) => isRec(p) || p === null)) return Object.assign({}, ...parts.filter(isRec))
      return parts.find((p) => p !== null) ?? null
    }
    const alt = Array.isArray(schema.oneOf) ? schema.oneOf : Array.isArray(schema.anyOf) ? schema.anyOf : null
    if (alt && alt.length > 0) return sample(alt[0], depth + 1, nextChain)
    const type = Array.isArray(schema.type) ? schema.type.find((t) => t !== 'null') : schema.type
    if (type === 'object' || isRec(schema.properties)) {
      const out: Rec = {}
      for (const [k, v] of Object.entries(rec(schema.properties))) {
        const prop = resolve(v)
        if (isRec(prop) && prop.readOnly === true) continue
        out[k] = sample(v, depth + 1, nextChain)
      }
      return out
    }
    if (type === 'array') {
      const item = sample(schema.items, depth + 1, nextChain)
      return item === null ? [] : [item]
    }
    if (type === 'integer' || type === 'number') return 0
    if (type === 'boolean') return true
    if (type === 'string') {
      switch (schema.format) {
        case 'date-time': return '2024-01-01T00:00:00Z'
        case 'date': return '2024-01-01'
        case 'email': return 'user@example.com'
        case 'uuid': return '00000000-0000-0000-0000-000000000000'
        case 'uri': case 'url': return 'https://example.com'
        default: return 'string'
      }
    }
    return null
  }
  const sampleOf = (schema: unknown) => sample(schema, 0, new Set())

  const scalar = (x: unknown): string => {
    if (x === undefined || x === null) return ''
    return typeof x === 'object' ? JSON.stringify(x) : String(x)
  }
  const paramExample = (p: Rec): string => {
    if (p.example !== undefined) return scalar(p.example)
    const examples = rec(p.examples)
    const first = Object.values(examples)[0]
    if (isRec(first) && first.value !== undefined) return scalar(first.value)
    const schema = resolve(p.schema)
    if (isRec(schema)) {
      if (schema.example !== undefined) return scalar(schema.example)
      if (schema.default !== undefined) return scalar(schema.default)
      if (Array.isArray(schema.enum) && schema.enum.length > 0) return scalar(schema.enum[0])
    }
    if (p.default !== undefined) return scalar(p.default)
    if (Array.isArray(p.enum) && p.enum.length > 0) return scalar(p.enum[0])
    return ''
  }

  // Base URL
  let baseUrl = ''
  let basePath = ''
  if (v2) {
    const host = str(doc.host)
    const path = str(doc.basePath).replace(/\/$/, '')
    if (host) baseUrl = `${str(arr(doc.schemes)[0]) || 'https'}://${host}${path}`
    else basePath = path
  } else {
    const server = recs(doc.servers)[0]
    if (server) {
      let url = str(server.url)
      for (const [k, v] of Object.entries(rec(server.variables))) url = url.split(`{${k}}`).join(str(rec(v).default))
      url = url.replace(/\/$/, '')
      if (/^[a-z][a-z0-9+.-]*:\/\//i.test(url)) baseUrl = url
      else basePath = url
    }
  }

  // Security
  const schemes = rec(v2 ? doc.securityDefinitions : rec(doc.components).securitySchemes)
  const authOf = (security: unknown): ApiAuth | null => {
    const reqs = recs(security)
    if (Array.isArray(security) && reqs.length === 0) return { type: 'none' }
    for (const r of reqs) {
      for (const name of Object.keys(r)) {
        const s = resolve(schemes[name])
        if (!isRec(s)) continue
        const type = str(s.type).toLowerCase()
        const scheme = str(s.scheme).toLowerCase()
        if ((type === 'http' && scheme === 'basic') || type === 'basic') return { type: 'basic', username: '{{username}}', password: '{{password}}' }
        if (type === 'http' && scheme === 'bearer') return { type: 'bearer', token: '{{token}}' }
        if (type === 'apikey' && (s.in === 'header' || s.in === 'query')) return { type: 'apikey', key: str(s.name), value: '{{apiKey}}', in: s.in }
        if (type === 'oauth2' || type === 'openidconnect') return { type: 'bearer', token: '{{token}}' }
      }
    }
    return null
  }

  const bundle = emptyBundle()
  const info = rec(doc.info)
  bundle.name = cleanName(str(info.title), 'API')
  if (baseUrl) bundle.baseUrl = baseUrl
  const collection = defaultScopeSpec('collection')
  const globalAuth = authOf(doc.security)
  if (globalAuth) collection.auth = globalAuth
  collection.docs = str(info.description)
  bundle.spec = collection

  const tagDocs = new Map<string, string>()
  for (const t of recs(doc.tags)) tagDocs.set(str(t.name), str(t.description))
  const folderRefs = new Map<string, string>()
  const folderFor = (tag: string): string => {
    let ref = folderRefs.get(tag)
    if (!ref) {
      ref = `tag:${tag}`
      folderRefs.set(tag, ref)
      const folder: ImportFolder = { ref, parentRef: null, name: cleanName(tag, 'Dossier') }
      const d = tagDocs.get(tag)
      if (d) folder.spec = { ...defaultScopeSpec('folder'), docs: d }
      bundle.folders.push(folder)
    }
    return ref
  }

  for (const [path, itemIn] of Object.entries(rec(doc.paths))) {
    const pathItem = rec(resolve(itemIn))
    const common = recs(arr(pathItem.parameters).map((p) => resolve(p)))
    for (const method of OPENAPI_METHODS) {
      const op = pathItem[method]
      if (!isRec(op)) continue
      const spec = defaultRequestSpec()
      spec.method = method.toUpperCase()
      spec.url = `{{baseUrl}}${basePath}${path.replace(/\{([^{}]+)\}/g, '{{$1}}')}`

      const params = new Map<string, Rec>()
      for (const p of [...common, ...recs(arr(op.parameters).map((p) => resolve(p)))]) params.set(`${str(p.in)}:${str(p.name)}`, p)
      const formFields: MultipartField[] = []
      let hasFile = false
      for (const p of params.values()) {
        const name = str(p.name)
        if (!name) continue
        const value = paramExample(p)
        const kv: KV = { name, value, enabled: p.required === true }
        if (str(p.description)) kv.description = str(p.description)
        switch (p.in) {
          case 'query': spec.params.push(kv); break
          case 'header': spec.headers.push({ ...kv, enabled: true }); break
          case 'path': if (value) spec.vars.pre.push({ name, value, enabled: true }); break
          case 'body': spec.body = { mode: 'json', content: JSON.stringify(sampleOf(p.schema), null, 2) }; break
          case 'formData':
            if (p.type === 'file') hasFile = true
            formFields.push({ name, value: p.type === 'file' ? '' : value, enabled: true, type: p.type === 'file' ? 'file' : 'text' })
            break
          default: break
        }
      }
      if (formFields.length > 0) {
        const consumes = arr(op.consumes ?? doc.consumes).map(str)
        spec.body = hasFile || consumes.some((c) => c.includes('multipart'))
          ? { mode: 'multipart', fields: formFields }
          : { mode: 'form', fields: formFields.map(({ name, value, enabled }) => ({ name, value, enabled })) }
      }

      const rb = resolve(op.requestBody)
      if (isRec(rb) && isRec(rb.content)) {
        const types = Object.keys(rb.content)
        const pick =
          types.find((t) => t.includes('json')) ??
          types.find((t) => t.includes('x-www-form-urlencoded')) ??
          types.find((t) => t.includes('multipart')) ??
          types.find((t) => t.includes('xml')) ??
          types.find((t) => t.startsWith('text/')) ??
          types[0]
        const media = rec(pick ? rb.content[pick] : undefined)
        const exampleOf = (): unknown => {
          if (media.example !== undefined) return media.example
          const first = Object.values(rec(media.examples))[0]
          const ex = resolve(first)
          if (isRec(ex) && ex.value !== undefined) return ex.value
          return sampleOf(media.schema)
        }
        if (pick?.includes('json')) {
          spec.body = { mode: 'json', content: JSON.stringify(exampleOf(), null, 2) }
          if (pick !== 'application/json') spec.headers.push({ name: 'Content-Type', value: pick, enabled: true })
        } else if (pick?.includes('x-www-form-urlencoded') || pick?.includes('multipart')) {
          const schema = rec(resolve(media.schema))
          const ex = rec(exampleOf())
          const fields: MultipartField[] = Object.entries(rec(schema.properties)).map(([name, propIn]) => {
            const prop = rec(resolve(propIn))
            const isFile = prop.format === 'binary' || prop.format === 'base64'
            return { name, value: isFile ? '' : scalar(ex[name]), enabled: true, type: isFile ? 'file' : 'text' }
          })
          spec.body = pick.includes('multipart')
            ? { mode: 'multipart', fields }
            : { mode: 'form', fields: fields.map(({ name, value, enabled }) => ({ name, value, enabled })) }
        } else if (pick?.includes('xml')) {
          const ex = exampleOf()
          spec.body = { mode: 'xml', content: typeof ex === 'string' ? ex : '' }
        } else if (pick) {
          const ex = exampleOf()
          spec.body = { mode: 'text', content: typeof ex === 'string' ? ex : ex === null ? '' : JSON.stringify(ex) }
        }
      }

      if (op.security !== undefined) {
        const auth = authOf(op.security)
        if (auth && JSON.stringify(auth) !== JSON.stringify(collection.auth)) spec.auth = auth
      }
      spec.docs = [str(op.summary) && str(op.description) ? str(op.summary) : '', str(op.description)].filter(Boolean).join('\n\n')
      spec.openapi = openApiOrigin(spec, path, str(op.operationId) || undefined)

      const tag = str(arr(op.tags)[0])
      bundle.requests.push({
        name: cleanName(str(op.summary) || str(op.operationId), `${spec.method} ${path}`),
        folderRef: tag ? folderFor(tag) : null,
        spec,
      })
    }
  }
  return bundle
}

// ═══ Bruno (JSON export and .bru files) ═════════════

const BRUNO_ASSERT_OPS: Record<string, AssertOp | null> = {
  eq: 'eq', neq: 'neq', gt: 'gt', gte: 'gte', lt: 'lt', lte: 'lte', contains: 'contains', notContains: 'notContains',
  matches: 'matches', startsWith: 'startsWith', endsWith: 'endsWith', length: 'length', isEmpty: 'isEmpty',
  isNotEmpty: 'isNotEmpty', isNull: 'isNull', isUndefined: 'isUndefined', isDefined: 'isDefined', isTruthy: 'isTruthy',
  isFalsy: 'isFalsy', isNumber: 'isNumber', isString: 'isString', isBoolean: 'isBoolean', isArray: 'isArray',
  isObject: 'isObject',
  // Not supported: dropped.
  in: null, notIn: null, between: null, notMatches: null, isJson: null,
}

/** `res.status` + `eq 200` → an assertion; null for the unsupported Bruno operators. */
export function parseBrunoAssert(expr: string, value: string, enabled = true): ApiAssert | null {
  const v = value.trim()
  const m = /^(\w+)(?:\s+([\s\S]*))?$/.exec(v)
  const word = m?.[1] ?? ''
  if (Object.prototype.hasOwnProperty.call(BRUNO_ASSERT_OPS, word)) {
    const op = BRUNO_ASSERT_OPS[word]
    return op ? { expr: expr.trim(), op, value: (m?.[2] ?? '').trim(), enabled } : null
  }
  // A bare value means `eq`.
  return { expr: expr.trim(), op: 'eq', value: v, enabled }
}

function brunoAuth(a: unknown, fallback: ApiAuth): ApiAuth {
  const x = rec(a)
  switch (x.mode) {
    case 'inherit': return { type: 'inherit' }
    case 'none': return { type: 'none' }
    case 'bearer': return { type: 'bearer', token: str(rec(x.bearer).token) }
    case 'basic': return { type: 'basic', username: str(rec(x.basic).username), password: str(rec(x.basic).password) }
    case 'apikey': {
      const k = rec(x.apikey)
      return { type: 'apikey', key: str(k.key), value: str(k.value), in: k.placement === 'queryparams' || k.placement === 'query' ? 'query' : 'header' }
    }
    case undefined: return fallback
    default: return { type: 'none' }
  }
}

function brunoKV(x: unknown): KV[] {
  return recs(x).filter((h) => str(h.name)).map((h) => ({ name: str(h.name), value: str(h.value), enabled: h.enabled !== false }))
}

function brunoBody(b: unknown, mode: string): ApiBody {
  const x = rec(b)
  switch (mode) {
    case 'json': return { mode: 'json', content: str(x.json) }
    case 'text': case 'sparql': return { mode: 'text', content: str(x.text ?? x.sparql) }
    case 'xml': return { mode: 'xml', content: str(x.xml) }
    case 'formUrlEncoded': case 'form-urlencoded': return { mode: 'form', fields: brunoKV(x.formUrlEncoded) }
    case 'multipartForm': case 'multipart-form':
      return {
        mode: 'multipart',
        fields: recs(x.multipartForm).filter((f) => str(f.name)).map((f) => {
          const isFile = f.type === 'file'
          const path = Array.isArray(f.value) ? str(f.value[0]) : str(f.value)
          const field: MultipartField = { name: str(f.name), value: isFile ? '' : path, enabled: f.enabled !== false, type: isFile ? 'file' : 'text' }
          if (isFile && path) field.fileName = basename(path)
          if (str(f.contentType)) field.contentType = str(f.contentType)
          return field
        }),
      }
    case 'graphql': {
      const g = rec(x.graphql)
      return { mode: 'graphql', query: str(g.query), variables: str(g.variables) }
    }
    case 'file': {
      const files = recs(x.file)
      const f = files.find((y) => y.selected !== false) ?? files[0]
      return binaryBody(f ? str(f.filePath) : '', f ? str(f.contentType) : '')
    }
    default: return { mode: 'none' }
  }
}

function brunoRules(x: unknown): ApiVarRule[] {
  return recs(x).filter((v) => str(v.name)).map((v) => ({ name: str(v.name), value: str(v.value), enabled: v.enabled !== false }))
}

/** A Bruno JSON request item (`{ name, request: { url, method, … } }`) → a request spec. */
function brunoRequestSpec(item: Rec): ApiRequestSpec {
  const r = rec(item.request)
  const spec = defaultRequestSpec()
  spec.method = (str(r.method) || 'GET').toUpperCase()
  spec.url = str(r.url)
  const params = recs(r.params)
  spec.params = brunoKV(params.filter((p) => p.type !== 'path'))
  // Path params (`/users/:id`) become `{{id}}` resolved by a pre-request variable.
  for (const p of params.filter((p) => p.type === 'path')) {
    const name = str(p.name)
    if (!name) continue
    const re = new RegExp(`/:${name.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')}(?=[/?#]|$)`, 'g')
    spec.url = spec.url.replace(re, `/{{${name}}}`)
    spec.vars.pre.push({ name, value: str(p.value), enabled: p.enabled !== false })
  }
  // The url's query string is repeated in Bruno's params: drop it when the params cover it.
  const query = /\?([^#]*)/.exec(spec.url)?.[1]
  if (query !== undefined && spec.params.length > 0) {
    const names = new Set(spec.params.map((p) => p.name))
    const keys = query.split('&').filter(Boolean).map((p) => safeDecode(p.split('=')[0] ?? ''))
    if (keys.every((k) => names.has(k))) spec.url = spec.url.replace(/\?[^#]*/, '')
  }
  spec.headers = brunoKV(r.headers)
  const body = rec(r.body)
  spec.body = brunoBody(body, str(body.mode) || (item.type === 'graphql-request' ? 'graphql' : 'none'))
  spec.auth = brunoAuth(r.auth, { type: 'inherit' })
  const vars = rec(r.vars)
  spec.vars.pre.push(...brunoRules(vars.req))
  spec.vars.post = brunoRules(vars.res)
  spec.asserts = recs(r.assertions)
    .map((a) => parseBrunoAssert(str(a.name), str(a.value), a.enabled !== false))
    .filter((a): a is ApiAssert => a !== null && !!a.expr)
  spec.script = { pre: str(rec(r.script).req), post: str(rec(r.script).res) }
  spec.tests = str(r.tests)
  spec.docs = str(r.docs)
  const settings = rec(item.settings ?? r.settings)
  const timeout = Number(settings.timeout)
  if (Number.isFinite(timeout) && timeout > 0) spec.settings.timeoutMs = Math.round(timeout)
  if (typeof settings.followRedirects === 'boolean') spec.settings.followRedirects = settings.followRedirects
  return spec
}

/** A Bruno `root` (collection.bru / folder.bru as JSON) → a scope spec. */
function brunoScopeSpec(root: unknown, kind: 'collection' | 'folder'): ApiScopeSpec {
  const x = rec(root)
  const r = rec(x.request)
  const spec = defaultScopeSpec(kind)
  spec.headers = brunoKV(r.headers)
  spec.auth = brunoAuth(r.auth, spec.auth)
  spec.vars = brunoRules(rec(r.vars).req).map((v) => ({ name: v.name, value: v.value, secret: false, enabled: v.enabled }))
  spec.script = { pre: str(rec(r.script).req), post: str(rec(r.script).res) }
  spec.tests = str(r.tests)
  spec.docs = str(x.docs ?? rec(x.request).docs)
  return spec
}

function brunoEnvironment(env: Rec): ImportEnvironment {
  return {
    name: cleanName(str(env.name), 'Environnement'),
    variables: recs(env.variables)
      .filter((v) => str(v.name))
      .map((v) => ({ name: str(v.name), value: str(v.value), secret: v.secret === true, enabled: v.enabled !== false })),
  }
}

function seqOf(x: Rec): number {
  const n = Number(x.seq ?? rec(x.meta).seq ?? rec(rec(x.root).meta).seq)
  return Number.isFinite(n) ? n : Number.MAX_SAFE_INTEGER
}

function bySeq<T extends Rec>(items: T[]): T[] {
  return items
    .map((item, i) => ({ item, i }))
    .sort((a, b) => seqOf(a.item) - seqOf(b.item) || a.i - b.i)
    .map((x) => x.item)
}

function isBrunoJson(doc: Rec): boolean {
  if (!Array.isArray(doc.items)) return false
  if (isRec(doc.brunoConfig) || doc.version === '1') return true
  return recs(doc.items).some((i) => ['http-request', 'graphql-request', 'folder', 'http'].includes(str(i.type)))
}

/** A Bruno collection exported as JSON. */
export function parseBrunoJson(json: unknown): ImportBundle {
  if (!isRec(json) || !isBrunoJson(json)) throw new Error("Ce fichier n'est pas une collection Bruno exportée en JSON.")
  const bundle = emptyBundle()
  bundle.name = cleanName(str(json.name), 'Collection Bruno')
  const spec = brunoScopeSpec(json.root, 'collection')
  bundle.spec = spec
  let n = 0
  const walk = (items: unknown, parentRef: string | null) => {
    for (const item of bySeq(recs(items))) {
      if (item.type === 'folder' || Array.isArray(item.items)) {
        const ref = `bru${++n}`
        const folder: ImportFolder = { ref, parentRef, name: cleanName(str(item.name ?? rec(rec(item.root).meta).name), 'Dossier') }
        const fspec = brunoScopeSpec(item.root, 'folder')
        if (hasScopeContent(fspec, 'folder')) folder.spec = fspec
        bundle.folders.push(folder)
        walk(item.items, ref)
      } else if (isRec(item.request)) {
        const rspec = brunoRequestSpec(item)
        bundle.requests.push({ name: cleanName(str(item.name), `${rspec.method} ${rspec.url}`), folderRef: parentRef, spec: rspec })
      }
    }
  }
  walk(json.items, null)
  bundle.environments = recs(json.environments).map(brunoEnvironment)
  return bundle
}

// ── .bru text format ─────────────────────────────────

export type BruEntry = { key: string; value: string; enabled: boolean }
export type BruBlock =
  | { kind: 'dict'; entries: BruEntry[] }
  | { kind: 'text'; text: string }
  | { kind: 'list'; items: string[] }

const BRU_TEXT_BLOCKS = new Set([
  'body:json', 'body:text', 'body:xml', 'body:sparql', 'body:graphql', 'body:graphql:vars', 'body',
  'script:pre-request', 'script:post-response', 'tests', 'docs',
])

function dedent(lines: string[], by: number): string[] {
  return lines.map((l) => {
    let i = 0
    while (i < by && l[i] === ' ') i++
    return l.slice(i)
  })
}

function commonIndent(lines: string[]): number {
  let min = Infinity
  for (const l of lines) {
    if (!l.trim()) continue
    min = Math.min(min, l.length - l.trimStart().length)
  }
  return Number.isFinite(min) ? min : 0
}

function parseDictLines(lines: string[]): BruEntry[] {
  const out: BruEntry[] = []
  for (let i = 0; i < lines.length; i++) {
    let t = lines[i]!.trim()
    if (!t) continue
    const enabled = !t.startsWith('~')
    if (!enabled) t = t.slice(1).trimStart()
    let key: string
    let value: string
    if (t.startsWith('"')) {
      const end = t.indexOf('"', 1)
      key = end > 0 ? t.slice(1, end) : t.slice(1)
      const rest = end > 0 ? t.slice(end + 1).trimStart() : ''
      value = rest.startsWith(':') ? rest.slice(1).trim() : rest.trim()
    } else {
      const colon = t.indexOf(':')
      key = colon < 0 ? t : t.slice(0, colon).trim()
      value = colon < 0 ? '' : t.slice(colon + 1).trim()
    }
    if (value === "'''") {
      const body: string[] = []
      i++
      while (i < lines.length && lines[i]!.trim() !== "'''") body.push(lines[i++]!)
      value = dedent(body, commonIndent(body)).join('\n')
    }
    out.push({ key, value, enabled })
  }
  return out
}

/** Splits a `.bru` file into its blocks (`meta { … }`, `body:json { … }`, `vars:secret [ … ]`). */
export function parseBruText(text: string): Record<string, BruBlock> {
  const lines = text.replace(/^\uFEFF/, '').replace(/\r\n?/g, '\n').split('\n')
  const blocks: Record<string, BruBlock> = {}
  let i = 0
  while (i < lines.length) {
    const line = lines[i]!.trimEnd()
    const open = /^([A-Za-z][\w:.-]*)\s*\{\s*(\})?$/.exec(line)
    const list = /^([A-Za-z][\w:.-]*)\s*\[(.*)$/.exec(line)
    if (open) {
      const tag = open[1]!
      const body: string[] = []
      i++
      if (!open[2]) {
        const isText = BRU_TEXT_BLOCKS.has(tag)
        let multiline = false
        while (i < lines.length) {
          const l = lines[i]!
          if (isText ? l.trimEnd() === '}' : !multiline && l.trim() === '}') break
          // A dict's multiline value (''' … ''') may hold a `}` line.
          if (!isText && (multiline ? l.trim() === "'''" : /:\s*'''$/.test(l.trim()))) multiline = !multiline
          body.push(l)
          i++
        }
        i++
      }
      blocks[tag] = BRU_TEXT_BLOCKS.has(tag)
        ? { kind: 'text', text: dedent(body, 2).join('\n').replace(/^\n+|\s+$/g, '') }
        : { kind: 'dict', entries: parseDictLines(body) }
      continue
    }
    if (list) {
      const tag = list[1]!
      let content = list[2] ?? ''
      i++
      if (!content.includes(']')) {
        while (i < lines.length && lines[i]!.trim() !== ']') content += '\n' + lines[i++]!
        i++
      } else {
        content = content.slice(0, content.lastIndexOf(']'))
      }
      const items = content
        .split(/[,\n]/)
        .map((s) => s.trim().replace(/^~/, ''))
        .filter(Boolean)
      blocks[tag] = { kind: 'list', items }
      continue
    }
    i++
  }
  return blocks
}

function dictOf(blocks: Record<string, BruBlock>, tag: string): BruEntry[] {
  const b = blocks[tag]
  return b?.kind === 'dict' ? b.entries : []
}

function textOf(blocks: Record<string, BruBlock>, tag: string): string | undefined {
  const b = blocks[tag]
  return b?.kind === 'text' ? b.text : undefined
}

function dictValue(entries: BruEntry[], key: string): string {
  return entries.find((e) => e.key === key)?.value ?? ''
}

function toKV(entries: BruEntry[]): Rec[] {
  return entries.map((e) => ({ name: e.key, value: e.value, enabled: e.enabled }))
}

function bruAuthJson(blocks: Record<string, BruBlock>, mode: string): Rec {
  const auth: Rec = { mode: mode || undefined }
  const bearer = dictOf(blocks, 'auth:bearer')
  const basic = dictOf(blocks, 'auth:basic')
  const apikey = dictOf(blocks, 'auth:apikey')
  auth.bearer = { token: dictValue(bearer, 'token') }
  auth.basic = { username: dictValue(basic, 'username'), password: dictValue(basic, 'password') }
  auth.apikey = { key: dictValue(apikey, 'key'), value: dictValue(apikey, 'value'), placement: dictValue(apikey, 'placement') }
  return auth
}

function bruMultipart(entries: BruEntry[]): Rec[] {
  return entries.map((e) => {
    let value = e.value
    let contentType = ''
    const ct = /\s*@contentType\(([^)]*)\)\s*$/.exec(value)
    if (ct) {
      contentType = ct[1]!.trim()
      value = value.slice(0, ct.index)
    }
    const file = /^@file\(([^)]*)\)$/.exec(value.trim())
    return file
      ? { name: e.key, value: file[1]!.split('|').map((s) => s.trim()), type: 'file', enabled: e.enabled, contentType }
      : { name: e.key, value, type: 'text', enabled: e.enabled, contentType }
  })
}

const BRU_METHODS = ['get', 'post', 'put', 'patch', 'delete', 'head', 'options', 'connect', 'trace']

/** A request `.bru` file → a Bruno JSON item (null if the file isn't a request). */
export function bruToRequestItem(text: string): Rec | null {
  const blocks = parseBruText(text)
  const methodTag = BRU_METHODS.find((m) => blocks[m])
  if (!methodTag) return null
  const meta = dictOf(blocks, 'meta')
  const http = dictOf(blocks, methodTag)
  const bodyMode = dictValue(http, 'body')
  const inferredMode =
    bodyMode ||
    (textOf(blocks, 'body:json') !== undefined ? 'json'
      : textOf(blocks, 'body:graphql') !== undefined ? 'graphql'
      : textOf(blocks, 'body:xml') !== undefined ? 'xml'
      : textOf(blocks, 'body:text') !== undefined ? 'text'
      : blocks['body:form-urlencoded'] ? 'formUrlEncoded'
      : blocks['body:multipart-form'] ? 'multipartForm'
      : blocks['body:file'] ? 'file'
      : 'none')
  const query = blocks['params:query'] ? dictOf(blocks, 'params:query') : dictOf(blocks, 'query')
  const settings = dictOf(blocks, 'settings')
  const item: Rec = {
    type: dictValue(meta, 'type') === 'graphql' ? 'graphql-request' : 'http-request',
    name: dictValue(meta, 'name'),
    seq: dictValue(meta, 'seq'),
    request: {
      method: methodTag.toUpperCase(),
      url: dictValue(http, 'url'),
      params: [
        ...toKV(query).map((p) => ({ ...p, type: 'query' })),
        ...toKV(dictOf(blocks, 'params:path')).map((p) => ({ ...p, type: 'path' })),
      ],
      headers: toKV(dictOf(blocks, 'headers')),
      body: {
        mode: inferredMode,
        json: textOf(blocks, 'body:json') ?? '',
        text: textOf(blocks, 'body:text') ?? textOf(blocks, 'body:sparql') ?? '',
        xml: textOf(blocks, 'body:xml') ?? '',
        formUrlEncoded: toKV(dictOf(blocks, 'body:form-urlencoded')),
        multipartForm: bruMultipart(dictOf(blocks, 'body:multipart-form')),
        file: bruMultipart(dictOf(blocks, 'body:file')).filter((f) => f.type === 'file')
          .map((f) => ({ filePath: str((f.value as string[])[0]), contentType: f.contentType, selected: f.enabled })),
        graphql: { query: textOf(blocks, 'body:graphql') ?? '', variables: textOf(blocks, 'body:graphql:vars') ?? '' },
      },
      auth: bruAuthJson(blocks, dictValue(http, 'auth')),
      vars: { req: toKV(dictOf(blocks, 'vars:pre-request')), res: toKV(dictOf(blocks, 'vars:post-response')) },
      assertions: toKV(dictOf(blocks, 'assert')),
      script: { req: textOf(blocks, 'script:pre-request') ?? '', res: textOf(blocks, 'script:post-response') ?? '' },
      tests: textOf(blocks, 'tests') ?? '',
      docs: textOf(blocks, 'docs') ?? '',
    },
    settings: { timeout: dictValue(settings, 'timeout'), followRedirects: dictValue(settings, 'followRedirects') === 'false' ? false : undefined },
  }
  return item
}

/** `collection.bru` / `folder.bru` → a Bruno JSON root. */
export function bruToRoot(text: string): Rec {
  const blocks = parseBruText(text)
  return {
    meta: { name: dictValue(dictOf(blocks, 'meta'), 'name'), seq: dictValue(dictOf(blocks, 'meta'), 'seq') },
    request: {
      headers: toKV(dictOf(blocks, 'headers')),
      auth: bruAuthJson(blocks, dictValue(dictOf(blocks, 'auth'), 'mode')),
      vars: { req: toKV(dictOf(blocks, 'vars:pre-request')) },
      script: { req: textOf(blocks, 'script:pre-request') ?? '', res: textOf(blocks, 'script:post-response') ?? '' },
      tests: textOf(blocks, 'tests') ?? '',
    },
    docs: textOf(blocks, 'docs') ?? '',
  }
}

/** `environments/<name>.bru` → an environment. */
export function bruToEnvironment(name: string, text: string): ImportEnvironment {
  const blocks = parseBruText(text)
  const variables: ApiVar[] = dictOf(blocks, 'vars').map((e) => ({ name: e.key, value: e.value, secret: false, enabled: e.enabled }))
  const secret = blocks['vars:secret']
  if (secret?.kind === 'list') {
    for (const n of secret.items) variables.push({ name: n, value: '', secret: true, enabled: true })
  } else if (secret?.kind === 'dict') {
    for (const e of secret.entries) variables.push({ name: e.key, value: '', secret: true, enabled: e.enabled })
  }
  return { name: cleanName(name, 'Environnement'), variables: variables.filter((v) => v.name) }
}

function normPath(p: string): string {
  return p.replace(/\\/g, '/').replace(/^\.\//, '').replace(/^\/+/, '')
}

function dirOf(p: string): string {
  const i = p.lastIndexOf('/')
  return i < 0 ? '' : p.slice(0, i)
}

/** A Bruno collection folder (bruno.json, collection.bru, folder.bru, requests, environments/*.bru). */
export function parseBruFiles(files: ImportFile[]): ImportBundle {
  const all = files
    .map((f) => ({ path: normPath(f.path), content: f.content }))
    .filter((f) => !/(^|\/)(node_modules|\.git)\//.test(f.path))
  const configs = all.filter((f) => basename(f.path) === 'bruno.json').sort((a, b) => a.path.length - b.path.length)
  let root: string
  if (configs[0]) {
    root = dirOf(configs[0].path)
  } else {
    const dirs = all.filter((f) => f.path.endsWith('.bru')).map((f) => dirOf(f.path).split('/').filter(Boolean))
    const first = dirs[0] ?? []
    let n = first.length
    for (const d of dirs) {
      let k = 0
      while (k < n && d[k] === first[k]) k++
      n = k
    }
    root = first.slice(0, n).join('/')
    // The common directory of the requests may be a sub-folder: climb out of "environments".
    if (root.endsWith('environments') && all.every((f) => !f.path.endsWith('.bru') || f.path.startsWith(root + '/'))) {
      root = dirOf(root)
    }
  }
  const prefix = root ? root + '/' : ''
  const rel = all.filter((f) => f.path.startsWith(prefix)).map((f) => ({ path: f.path.slice(prefix.length), content: f.content }))

  const bundle = emptyBundle()
  let name = root.split('/').pop() || 'Collection Bruno'
  const config = configs[0]
  if (config) {
    try {
      const json = rec(JSON.parse(config.content))
      if (str(json.name)) name = str(json.name)
    } catch {
      // keep the folder name
    }
  }
  bundle.name = cleanName(name, 'Collection Bruno')

  const folderRoots = new Map<string, Rec>()
  const requests: { dir: string; item: Rec }[] = []
  for (const f of rel) {
    if (!f.path.toLowerCase().endsWith('.bru')) continue
    const base = basename(f.path)
    const dir = dirOf(f.path)
    try {
      if (f.path === 'collection.bru') {
        bundle.spec = brunoScopeSpec(bruToRoot(f.content), 'collection')
      } else if (dir === 'environments') {
        bundle.environments.push(bruToEnvironment(base.replace(/\.bru$/i, ''), f.content))
      } else if (base === 'folder.bru') {
        folderRoots.set(dir, bruToRoot(f.content))
      } else {
        const item = bruToRequestItem(f.content)
        if (item) {
          if (!str(item.name)) item.name = base.replace(/\.bru$/i, '')
          requests.push({ dir, item })
        }
      }
    } catch {
      // A broken file is skipped; the others are still imported.
    }
  }
  if (requests.length === 0 && !bundle.spec && bundle.environments.length === 0 && !config) {
    throw new Error('Aucune requête Bruno (.bru) trouvée dans les fichiers.')
  }

  const dirs = new Set<string>()
  const addDir = (d: string) => {
    for (let cur = d; cur; cur = dirOf(cur)) dirs.add(cur)
  }
  for (const r of requests) addDir(r.dir)
  for (const d of folderRoots.keys()) addDir(d)
  const sortedDirs = [...dirs].sort((a, b) => {
    const da = a.split('/').length
    const db = b.split('/').length
    if (da !== db) return da - db
    const sa = seqOf(folderRoots.get(a) ?? {})
    const sb = seqOf(folderRoots.get(b) ?? {})
    return sa - sb || a.localeCompare(b)
  })
  for (const d of sortedDirs) {
    const fr = folderRoots.get(d)
    const folder: ImportFolder = {
      ref: d,
      parentRef: dirOf(d) || null,
      name: cleanName(str(rec(fr?.meta).name), d.split('/').pop() ?? d),
    }
    if (fr) {
      const spec = brunoScopeSpec(fr, 'folder')
      if (hasScopeContent(spec, 'folder')) folder.spec = spec
    }
    bundle.folders.push(folder)
  }
  const ordered = requests
    .map((r, i) => ({ ...r, i }))
    .sort((a, b) => a.dir.localeCompare(b.dir) || seqOf(a.item) - seqOf(b.item) || a.i - b.i)
  for (const r of ordered) {
    const spec = brunoRequestSpec(r.item)
    bundle.requests.push({ name: cleanName(str(r.item.name), `${spec.method} ${spec.url}`), folderRef: r.dir || null, spec })
  }
  return bundle
}

// ═══ Insomnia v4 ═══════════════════════════════════

function insVars(s: string): string {
  return s.replace(/\{\{\s*_\.([^{}\s]+)\s*\}\}/g, '{{$1}}')
}

function flatten(data: unknown, prefix = '', out: Record<string, string> = {}): Record<string, string> {
  if (!isRec(data)) return out
  for (const [k, v] of Object.entries(data)) {
    const key = prefix ? `${prefix}.${k}` : k
    if (isRec(v)) flatten(v, key, out)
    else out[key] = typeof v === 'string' ? insVars(v) : Array.isArray(v) ? JSON.stringify(v) : str(v)
  }
  return out
}

function insAuth(a: unknown, fallback: ApiAuth): ApiAuth {
  const x = rec(a)
  if (!x.type) return fallback
  if (x.disabled === true || x.type === 'none') return { type: 'none' }
  switch (x.type) {
    case 'bearer': return { type: 'bearer', token: insVars(str(x.token)) }
    case 'basic': return { type: 'basic', username: insVars(str(x.username)), password: insVars(str(x.password)) }
    case 'apikey': return { type: 'apikey', key: insVars(str(x.key)), value: insVars(str(x.value)), in: x.addTo === 'queryParams' ? 'query' : 'header' }
    default: return { type: 'none' }
  }
}

function insKV(x: unknown): KV[] {
  return recs(x)
    .filter((h) => str(h.name))
    .map((h) => {
      const kv: KV = { name: insVars(str(h.name)), value: insVars(str(h.value)), enabled: h.disabled !== true }
      if (str(h.description)) kv.description = str(h.description)
      return kv
    })
}

function insBody(b: unknown): ApiBody {
  const x = rec(b)
  const mime = str(x.mimeType).toLowerCase()
  const text = insVars(str(x.text))
  if (mime.includes('x-www-form-urlencoded')) return { mode: 'form', fields: insKV(x.params) }
  if (str(x.fileName) && !mime.includes('multipart')) return binaryBody(str(x.fileName), str(x.mimeType))
  if (mime.includes('multipart')) {
    return {
      mode: 'multipart',
      fields: recs(x.params).filter((p) => str(p.name)).map((p) => {
        const isFile = p.type === 'file'
        const field: MultipartField = { name: str(p.name), value: isFile ? '' : insVars(str(p.value)), enabled: p.disabled !== true, type: isFile ? 'file' : 'text' }
        if (isFile && str(p.fileName)) field.fileName = basename(str(p.fileName))
        return field
      }),
    }
  }
  if (mime.includes('graphql')) {
    try {
      const g = rec(JSON.parse(text))
      return { mode: 'graphql', query: str(g.query), variables: g.variables ? JSON.stringify(g.variables, null, 2) : '' }
    } catch {
      return { mode: 'graphql', query: text, variables: '' }
    }
  }
  if (!text) return { mode: 'none' }
  if (mime.includes('json')) return { mode: 'json', content: text }
  if (mime.includes('xml')) return { mode: 'xml', content: text }
  return { mode: 'text', content: text }
}

function isInsomnia(doc: Rec): boolean {
  return Array.isArray(doc.resources) && (doc._type === 'export' || doc.__export_format !== undefined)
}

/** Insomnia export v4 (best effort). */
export function parseInsomnia(json: unknown): ImportBundle {
  if (!isRec(json) || !isInsomnia(json)) throw new Error("Ce fichier n'est pas un export Insomnia (format v4).")
  const resources = recs(json.resources)
  const workspace = resources.find((r) => r._type === 'workspace')
  const wsId = workspace ? str(workspace._id) : ''
  const groups = resources.filter((r) => r._type === 'request_group')
  const groupIds = new Set(groups.map((g) => str(g._id)))
  const bundle = emptyBundle()
  bundle.name = cleanName(str(workspace?.name), 'Collection Insomnia')

  const envs = resources.filter((r) => r._type === 'environment')
  const base = envs.find((e) => str(e.parentId) === wsId) ?? envs.find((e) => !envs.some((o) => str(o._id) === str(e.parentId)))
  const collection = defaultScopeSpec('collection')
  if (base) {
    collection.vars = Object.entries(flatten(base.data)).map(([name, value]) => ({ name, value, secret: false, enabled: true }))
  }
  bundle.spec = collection
  for (const e of envs) {
    if (e === base) continue
    bundle.environments.push({
      name: cleanName(str(e.name), 'Environnement'),
      variables: Object.entries(flatten(e.data)).map(([name, value]) => ({ name, value, secret: e.isPrivate === true, enabled: true })),
    })
  }

  // Parents first.
  const depth = (g: Rec): number => {
    let d = 0
    let cur: Rec | undefined = g
    const seen = new Set<string>()
    while (cur && groupIds.has(str(cur.parentId)) && !seen.has(str(cur._id)) && d < 50) {
      seen.add(str(cur._id))
      cur = groups.find((x) => str(x._id) === str(cur?.parentId))
      d++
    }
    return d
  }
  for (const g of [...groups].sort((a, b) => depth(a) - depth(b) || Number(a.metaSortKey ?? 0) - Number(b.metaSortKey ?? 0))) {
    const parent = str(g.parentId)
    const folder: ImportFolder = { ref: str(g._id), parentRef: groupIds.has(parent) ? parent : null, name: cleanName(str(g.name), 'Dossier') }
    const spec = defaultScopeSpec('folder')
    spec.headers = insKV(g.headers)
    spec.auth = insAuth(g.authentication, spec.auth)
    spec.vars = Object.entries(flatten(g.environment)).map(([name, value]) => ({ name, value, secret: false, enabled: true }))
    spec.docs = str(g.description)
    if (hasScopeContent(spec, 'folder')) folder.spec = spec
    bundle.folders.push(folder)
  }

  const reqs = resources
    .filter((r) => r._type === 'request')
    .sort((a, b) => Number(a.metaSortKey ?? 0) - Number(b.metaSortKey ?? 0))
  for (const r of reqs) {
    const spec = defaultRequestSpec()
    spec.method = (str(r.method) || 'GET').toUpperCase()
    spec.url = insVars(str(r.url))
    spec.params = insKV(r.parameters)
    spec.headers = insKV(r.headers)
    spec.body = insBody(r.body)
    spec.auth = insAuth(r.authentication, { type: 'inherit' })
    spec.docs = str(r.description)
    const parent = str(r.parentId)
    bundle.requests.push({ name: cleanName(str(r.name), `${spec.method} ${spec.url}`), folderRef: groupIds.has(parent) ? parent : null, spec })
  }
  return bundle
}

// ═══ Detection ═════════════════════════════════════

function isBrunoEnvironmentJson(doc: Rec): boolean {
  return typeof doc.name === 'string' && Array.isArray(doc.variables) && !Array.isArray(doc.items) && !doc.info
}

function prefixRefs(b: ImportBundle, prefix: string): ImportBundle {
  const p = (r: string | null) => (r === null ? null : `${prefix}${r}`)
  return {
    ...b,
    folders: b.folders.map((f) => ({ ...f, ref: `${prefix}${f.ref}`, parentRef: p(f.parentRef) })),
    requests: b.requests.map((r) => ({ ...r, folderRef: p(r.folderRef) })),
  }
}

const UNKNOWN_FORMAT = 'Formats pris en charge : Postman (v2.0/v2.1), OpenAPI 3 / Swagger 2 (JSON ou YAML), Bruno (JSON ou dossier .bru), Insomnia (v4) et cURL.'

/**
 * Recognizes the format of the given files and parses them. A Bruno folder is given as all its files;
 * several JSON/YAML files are merged (e.g. a Postman collection and its environments).
 */
export function detectAndParse(input: { files: ImportFile[] }): ImportBundle {
  const files = (input?.files ?? []).filter((f) => f && typeof f.content === 'string' && typeof f.path === 'string')
  if (files.length === 0) throw new Error('Aucun fichier à importer.')
  if (files.some((f) => /\.bru$/i.test(f.path) || basename(normPath(f.path)) === 'bruno.json')) {
    return parseBruFiles(files)
  }

  let main: ImportBundle | null = null
  const environments: ImportEnvironment[] = []
  for (const [idx, f] of files.entries()) {
    const text = f.content.replace(/^\uFEFF/, '')
    let bundle: ImportBundle | null = null
    if (/^\s*curl(\.exe)?\s/i.test(text)) {
      const { name, spec } = parseCurl(text)
      bundle = { ...emptyBundle(), requests: [{ name, folderRef: null, spec }] }
    } else {
      const doc = parseStructured(text)
      if (!isRec(doc)) throw new Error(`Format non reconnu (${basename(f.path) || 'fichier'}). ${UNKNOWN_FORMAT}`)
      if (isPostmanCollection(doc)) bundle = parsePostman(doc)
      else if (isPostmanEnvironment(doc)) environments.push(parsePostmanEnvironment(doc))
      else if (typeof doc.openapi === 'string' || doc.swagger !== undefined) bundle = parseOpenApi(doc)
      else if (isBrunoJson(doc)) bundle = parseBrunoJson(doc)
      else if (isInsomnia(doc)) bundle = parseInsomnia(doc)
      else if (isBrunoEnvironmentJson(doc)) environments.push(brunoEnvironment(doc))
      else throw new Error(`Format non reconnu (${basename(f.path) || 'fichier'}). ${UNKNOWN_FORMAT}`)
    }
    if (!bundle) continue
    if (!main) {
      main = files.length > 1 ? prefixRefs(bundle, `${idx}:`) : bundle
    } else {
      const extra = prefixRefs(bundle, `${idx}:`)
      main.folders.push(...extra.folders)
      main.requests.push(...extra.requests)
      main.environments.push(...extra.environments)
    }
  }
  const result: ImportBundle = main ?? emptyBundle()
  result.environments = [...result.environments, ...environments]
  return result
}
