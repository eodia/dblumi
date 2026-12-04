/**
 * Reading the OpenAPI 3 document served at `/api/docs/openapi.json`: the operations grouped by
 * tag, their schemas (references resolved) and sample bodies for the code snippets.
 */
import type { TranslationKey } from '@/i18n'

export type Translate = (key: TranslationKey, replacements?: Record<string, string | number>) => string

export const METHODS = ['get', 'post', 'put', 'patch', 'delete'] as const
export type Method = (typeof METHODS)[number]

export interface JsonSchema {
  readonly $ref?: string
  readonly type?: string | readonly string[]
  readonly title?: string
  readonly description?: string
  readonly properties?: Readonly<Record<string, JsonSchema>>
  readonly required?: readonly string[]
  readonly items?: JsonSchema
  readonly additionalProperties?: boolean | JsonSchema
  readonly enum?: readonly unknown[]
  readonly const?: unknown
  readonly oneOf?: readonly JsonSchema[]
  readonly anyOf?: readonly JsonSchema[]
  readonly allOf?: readonly JsonSchema[]
  readonly format?: string
  readonly default?: unknown
  readonly example?: unknown
  readonly nullable?: boolean
  readonly minLength?: number
  readonly maxLength?: number
  readonly minimum?: number
  readonly maximum?: number
  readonly minItems?: number
  readonly maxItems?: number
}

export interface OpenApiParameter {
  readonly name: string
  readonly in: 'path' | 'query' | 'header' | 'cookie'
  readonly required?: boolean
  readonly description?: string
  readonly schema?: JsonSchema
}

type Content = Readonly<Record<string, { readonly schema?: JsonSchema }>>

export interface OpenApiOperation {
  readonly tags?: readonly string[]
  readonly summary?: string
  readonly description?: string
  readonly deprecated?: boolean
  readonly parameters?: readonly OpenApiParameter[]
  readonly requestBody?: { readonly required?: boolean; readonly content?: Content }
  readonly security?: readonly unknown[]
  readonly responses?: Readonly<Record<string, { readonly description?: string; readonly content?: Content }>>
}

type PathItem = Partial<Record<Method, OpenApiOperation>> & { readonly parameters?: readonly OpenApiParameter[] }

export interface OpenApiDoc {
  readonly openapi: string
  readonly info: { readonly title: string; readonly version: string; readonly description?: string }
  readonly tags?: readonly { readonly name: string; readonly description?: string }[]
  readonly paths: Readonly<Record<string, PathItem>>
  readonly components?: { readonly schemas?: Readonly<Record<string, JsonSchema>> }
}

export interface EndpointResponse {
  readonly status: string
  readonly description: string
  readonly contentType?: string
  readonly schema?: JsonSchema
}

export interface Endpoint {
  readonly id: string
  readonly method: Method
  readonly path: string
  readonly tag: string
  readonly summary: string
  readonly description?: string
  readonly deprecated: boolean
  readonly parameters: readonly OpenApiParameter[]
  readonly body?: JsonSchema
  readonly bodyType?: string
  readonly bodyRequired: boolean
  /** Callable without a token (`security: []`): health, login… */
  readonly public: boolean
  readonly responses: readonly EndpointResponse[]
}

export interface EndpointGroup {
  readonly tag: string
  readonly endpoints: readonly Endpoint[]
}

export const OTHER_TAG = 'Other'

export const endpointId = (method: Method, path: string) =>
  `${method}-${path.replace(/[^A-Za-z0-9]+/g, '-').replace(/^-|-$/g, '')}`

/** A JSON body first, else the first declared media type. */
function pickContent(content: Content | undefined): { type: string; schema?: JsonSchema } | undefined {
  if (!content) return undefined
  const type = 'application/json' in content ? 'application/json' : Object.keys(content)[0]
  if (!type) return undefined
  const schema = content[type]?.schema
  return schema ? { type, schema } : { type }
}

/** Every operation, grouped by tag in the order the document declares its tags. */
export function endpointsOf(doc: OpenApiDoc): EndpointGroup[] {
  const groups = new Map<string, Endpoint[]>()
  for (const tag of doc.tags ?? []) groups.set(tag.name, [])
  for (const [path, item] of Object.entries(doc.paths ?? {})) {
    for (const method of METHODS) {
      const op = item[method]
      if (!op) continue
      const tag = op.tags?.[0] ?? OTHER_TAG
      // Operation parameters override the path-level ones of the same name and place.
      const own = op.parameters ?? []
      const inherited = (item.parameters ?? []).filter((p) => !own.some((o) => o.name === p.name && o.in === p.in))
      const body = pickContent(op.requestBody?.content)
      const e: Endpoint = {
        id: endpointId(method, path),
        method,
        path,
        tag,
        summary: op.summary ?? `${method.toUpperCase()} ${path}`,
        ...(op.description ? { description: op.description } : {}),
        deprecated: op.deprecated ?? false,
        parameters: [...inherited, ...own],
        ...(body?.schema ? { body: body.schema, bodyType: body.type } : {}),
        bodyRequired: op.requestBody?.required ?? false,
        public: Array.isArray(op.security) && op.security.length === 0,
        responses: Object.entries(op.responses ?? {}).map(([status, r]) => {
          const c = pickContent(r.content)
          return {
            status,
            description: r.description ?? '',
            ...(c ? { contentType: c.type } : {}),
            ...(c?.schema ? { schema: c.schema } : {}),
          }
        }),
      }
      groups.set(tag, [...(groups.get(tag) ?? []), e])
    }
  }
  return [...groups.entries()].filter(([, endpoints]) => endpoints.length).map(([tag, endpoints]) => ({ tag, endpoints }))
}

/** Lower case, without accents: what the search compares. */
export const fold = (s: string) => s.normalize('NFD').replace(/\p{M}/gu, '').toLowerCase()

/** The groups keeping only the endpoints matching every word of `query` (method, path, summary, tag…). */
export function filterGroups(groups: readonly EndpointGroup[], query: string, tagLabel: (tag: string) => string = (t) => t): EndpointGroup[] {
  const words = fold(query).split(/\s+/).filter(Boolean)
  if (!words.length) return [...groups]
  return groups
    .map((g) => ({
      tag: g.tag,
      endpoints: g.endpoints.filter((e) => {
        const text = fold(`${e.method} ${e.path} ${e.summary} ${e.description ?? ''} ${g.tag} ${tagLabel(g.tag)}`)
        return words.every((w) => text.includes(w))
      }),
    }))
    .filter((g) => g.endpoints.length)
}

/** The schema a `$ref` points to, and its name in `components.schemas`. */
export function resolve(schema: JsonSchema, doc: OpenApiDoc): { schema: JsonSchema; ref?: string } {
  let current = schema
  let ref: string | undefined
  // A chain of references ends; a broken or cyclic one leaves the last schema as it is.
  for (let i = 0; i < 8 && current.$ref; i++) {
    const name = current.$ref.replace(/^#\/components\/schemas\//, '')
    const target = doc.components?.schemas?.[name]
    if (!target) break
    ref = name
    current = target
  }
  return ref ? { schema: current, ref } : { schema: current }
}

const typesOf = (s: JsonSchema): string[] => (Array.isArray(s.type) ? [...s.type] : typeof s.type === 'string' ? [s.type] : [])

/** `string (uuid)`, `integer`, `Connection`, `string[]`… as the tree shows it. */
export function typeLabel(schema: JsonSchema, doc: OpenApiDoc): string {
  const { schema: s, ref } = resolve(schema, doc)
  if (s.const !== undefined) return JSON.stringify(s.const)
  if (s.enum) return s.enum.length === 1 ? JSON.stringify(s.enum[0]) : 'enum'
  if (s.oneOf || s.anyOf) return 'oneOf'
  const t = typesOf(s).filter((x) => x !== 'null')
  if (t[0] === 'array') return `${s.items ? typeLabel(s.items, doc) : 'any'}[]`
  if (t[0] === 'object' || (!t.length && s.properties)) return ref ?? 'object'
  if (!t.length) return ref ?? 'any'
  return t.join(' | ') + (s.format ? ` (${s.format})` : '')
}

export const isNullable = (schema: JsonSchema): boolean =>
  schema.nullable === true ||
  typesOf(schema).includes('null') ||
  !!schema.anyOf?.some((v) => typesOf(v).includes('null') && Object.keys(v).length === 1)

/** Lengths, bounds, item counts and default: what a value must respect, in a few words. */
export function constraintsOf(s: JsonSchema, t: Translate): string[] {
  const out: string[] = []
  if (s.minLength !== undefined && s.maxLength !== undefined) out.push(t('integrations.rule.chars', { min: s.minLength, max: s.maxLength }))
  else if (s.maxLength !== undefined) out.push(t('integrations.rule.maxChars', { max: s.maxLength }))
  else if (s.minLength !== undefined && s.minLength > 0) out.push(t('integrations.rule.minChars', { min: s.minLength }))
  if (s.minimum !== undefined) out.push(`≥ ${s.minimum}`)
  if (s.maximum !== undefined) out.push(`≤ ${s.maximum}`)
  if (s.minItems !== undefined && s.minItems > 0) out.push(t('integrations.rule.minItems', { min: s.minItems }))
  if (s.maxItems !== undefined) out.push(t('integrations.rule.maxItems', { max: s.maxItems }))
  if (s.default !== undefined) out.push(t('integrations.rule.default', { value: JSON.stringify(s.default) }))
  return out
}

/** The variants of a union, without the bare `null` one (shown as nullable instead). */
export function variantsOf(s: JsonSchema): JsonSchema[] {
  return [...(s.oneOf ?? s.anyOf ?? [])].filter((v) => !(typesOf(v).length === 1 && typesOf(v)[0] === 'null' && !v.properties))
}

/** What tells a variant apart: `kind = sql`, else its type and rank. */
export function variantLabel(v: JsonSchema, doc: OpenApiDoc, index: number): string {
  const s = resolve(v, doc).schema
  for (const [name, p] of Object.entries(s.properties ?? {})) {
    const value = p.const ?? (p.enum?.length === 1 ? p.enum[0] : undefined)
    if (value !== undefined) return `${name} = ${String(value)}`
  }
  return `${typeLabel(v, doc)} · ${index + 1}`
}

function mergeAllOf(s: JsonSchema, doc: OpenApiDoc): JsonSchema {
  const parts = (s.allOf ?? []).map((p) => resolve(p, doc).schema)
  return {
    ...s,
    properties: Object.assign({}, s.properties, ...parts.map((p) => p.properties ?? {})),
    required: [...(s.required ?? []), ...parts.flatMap((p) => p.required ?? [])],
  }
}

/** The fields a schema opens on: an object's properties (allOf merged), or those of an array's items. */
export function childrenOf(schema: JsonSchema, doc: OpenApiDoc): { props: [string, JsonSchema][]; required: Set<string>; variants: JsonSchema[] } {
  let s = resolve(schema, doc).schema
  if (s.items && typesOf(s).includes('array')) s = resolve(s.items, doc).schema
  if (s.allOf?.length) s = mergeAllOf(s, doc)
  return {
    props: Object.entries(s.properties ?? {}),
    required: new Set(s.required ?? []),
    variants: variantsOf(s),
  }
}

// ── Samples ─────────────────────────────────────────────────────────────────

/** Bodies written by hand where a generated one would say little. */
const EXAMPLES: Record<string, unknown> = {
  'post /api/v1/query': { connectionId: '<connectionId>', sql: 'SELECT 1', limit: 100 },
  'post /api/v1/me/tokens': { name: 'Reporting script', surfaces: ['api'], expiresDays: 90 },
  'post /api/v1/auth/login': { email: 'you@example.com', password: '<password>' },
}

function sample(schema: JsonSchema, doc: OpenApiDoc, name: string, depth: number): unknown {
  const { schema: s } = resolve(schema, doc)
  if (depth > 6) return null
  if (s.example !== undefined) return s.example
  if (s.const !== undefined) return s.const
  if (s.default !== undefined) return s.default
  if (s.enum?.length) return s.enum[0]
  const variants = variantsOf(s)
  if (variants[0]) return sample(variants[0], doc, name, depth + 1)
  if (s.allOf?.length) return Object.assign({}, ...s.allOf.map((p) => sample(p, doc, name, depth + 1)))
  const t = typesOf(s).filter((x) => x !== 'null')[0] ?? (s.properties ? 'object' : undefined)
  switch (t) {
    case 'object': {
      const props = Object.entries(s.properties ?? {})
      const required = new Set(s.required ?? [])
      // The required fields, or the first few when none is: an example, not an inventory.
      const shown = required.size ? props.filter(([k]) => required.has(k)) : props.slice(0, 3)
      return Object.fromEntries(shown.map(([k, p]) => [k, sample(p, doc, k, depth + 1)]))
    }
    case 'array':
      return s.items ? [sample(s.items, doc, name, depth + 1)] : []
    case 'integer':
    case 'number':
      return s.minimum ?? 1
    case 'boolean':
      return true
    case 'string':
      if (s.format === 'email' || name === 'email') return 'you@example.com'
      if (s.format === 'date-time') return '2026-01-01T00:00:00Z'
      if (s.format === 'uri' || /url$/i.test(name)) return 'https://example.com'
      return name ? `<${name}>` : '<text>'
    default:
      return null
  }
}

/** A sample of what `schema` describes. */
export function exampleOf(schema: JsonSchema, doc: OpenApiDoc): unknown {
  return sample(schema, doc, '', 0)
}

export function exampleBody(e: Endpoint, doc: OpenApiDoc): unknown {
  const key = `${e.method} ${e.path}`
  if (key in EXAMPLES) return EXAMPLES[key]
  return e.body ? sample(e.body, doc, '', 0) : undefined
}

/** The full URL with `<id>` placeholders for path parameters and the required query parameters. */
export function exampleUrl(e: Endpoint, origin: string): string {
  const path = e.path.replace(/\{([^}]+)\}/g, '<$1>')
  const query = e.parameters.filter((p) => p.in === 'query' && p.required).map((p) => `${encodeURIComponent(p.name)}=<${p.name}>`)
  return `${origin.replace(/\/+$/, '')}${path}${query.length ? `?${query.join('&')}` : ''}`
}
