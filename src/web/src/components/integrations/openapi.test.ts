import { describe, expect, it } from 'vitest'
import {
  childrenOf,
  constraintsOf,
  endpointsOf,
  exampleBody,
  exampleUrl,
  filterGroups,
  isNullable,
  resolve,
  typeLabel,
  variantLabel,
  type OpenApiDoc,
} from './openapi'

const doc: OpenApiDoc = {
  openapi: '3.0.3',
  info: { title: 'dblumi API', version: '1.0.0' },
  tags: [{ name: 'Health' }, { name: 'Connections' }, { name: 'Unused' }],
  components: {
    schemas: {
      Problem: { type: 'object', properties: { title: { type: 'string' }, status: { type: 'integer' } }, required: ['title'] },
      Alias: { $ref: '#/components/schemas/Connection' },
      Connection: {
        type: 'object',
        required: ['name'],
        properties: { id: { type: 'string', format: 'uuid' }, name: { type: 'string', minLength: 1, maxLength: 100 }, port: { type: 'integer', nullable: true } },
      },
    },
  },
  paths: {
    '/api/v1/connections/{id}': {
      parameters: [{ name: 'id', in: 'path', required: true, schema: { type: 'string' } }],
      get: {
        tags: ['Connections'],
        summary: 'Get a connection',
        parameters: [{ name: 'verbose', in: 'query', required: true, schema: { type: 'boolean' } }],
        responses: {
          '200': { description: 'OK', content: { 'application/json': { schema: { $ref: '#/components/schemas/Alias' } } } },
          '404': { description: 'Not found', content: { 'application/json': { schema: { $ref: '#/components/schemas/Problem' } } } },
        },
      },
      put: {
        tags: ['Connections'],
        requestBody: { required: true, content: { 'application/json': { schema: { $ref: '#/components/schemas/Connection' } } } },
        responses: { '204': { description: 'Updated' } },
      },
    },
    '/api/health': { get: { tags: ['Health'], summary: 'Health check', security: [], responses: { '200': { description: 'OK' } } } },
    '/api/v1/misc': { post: { summary: 'Untagged', responses: {} } },
  },
}

describe('endpointsOf', () => {
  const groups = endpointsOf(doc)

  it('groups by tag in the declared order, drops empty tags and gathers untagged ones last', () => {
    expect(groups.map((g) => g.tag)).toEqual(['Health', 'Connections', 'Other'])
  })

  it('merges path-level parameters, flags public operations and reads the bodies', () => {
    const [get, put] = groups[1]!.endpoints
    expect(get!.id).toBe('get-api-v1-connections-id')
    expect(get!.parameters.map((p) => `${p.in}:${p.name}`)).toEqual(['path:id', 'query:verbose'])
    expect(get!.public).toBe(false)
    expect(get!.responses[0]).toMatchObject({ status: '200', contentType: 'application/json' })
    expect(put!.summary).toBe('PUT /api/v1/connections/{id}')
    expect(put!.bodyRequired).toBe(true)
    expect(put!.bodyType).toBe('application/json')
    expect(groups[0]!.endpoints[0]!.public).toBe(true)
  })
})

describe('schemas', () => {
  it('follows chains of references and names the target', () => {
    const r = resolve({ $ref: '#/components/schemas/Alias' }, doc)
    expect(r.ref).toBe('Connection')
    expect(r.schema.required).toEqual(['name'])
    expect(resolve({ $ref: '#/components/schemas/Missing' }, doc).ref).toBeUndefined()
  })

  it('labels types', () => {
    expect(typeLabel({ $ref: '#/components/schemas/Alias' }, doc)).toBe('Connection')
    expect(typeLabel({ type: 'array', items: { type: 'string', format: 'uuid' } }, doc)).toBe('string (uuid)[]')
    expect(typeLabel({ type: 'string', enum: ['api', 'mcp'] }, doc)).toBe('enum')
    expect(typeLabel({ type: ['string', 'null'] }, doc)).toBe('string')
    expect(isNullable({ type: 'integer', nullable: true })).toBe(true)
    expect(variantLabel({ type: 'object', properties: { kind: { const: 'sql' } } }, doc, 0)).toBe('kind = sql')
  })

  it('opens arrays on their items and merges allOf', () => {
    const items = childrenOf({ type: 'array', items: { $ref: '#/components/schemas/Connection' } }, doc)
    expect(items.props.map(([k]) => k)).toEqual(['id', 'name', 'port'])
    expect(items.required.has('name')).toBe(true)
    const merged = childrenOf({ allOf: [{ $ref: '#/components/schemas/Problem' }, { type: 'object', properties: { extra: { type: 'string' } } }] }, doc)
    expect(merged.props.map(([k]) => k)).toEqual(['title', 'status', 'extra'])
  })

  it('describes constraints', () => {
    const t = (key: string, r?: Record<string, string | number>) => `${key}${r ? JSON.stringify(r) : ''}`
    expect(constraintsOf({ minLength: 1, maxLength: 100 }, t)).toEqual(['integrations.rule.chars{"min":1,"max":100}'])
    expect(constraintsOf({ minimum: 1, maximum: 10, default: 5 }, t)).toEqual(['≥ 1', '≤ 10', 'integrations.rule.default{"value":"5"}'])
  })
})

describe('examples', () => {
  const [get, put] = endpointsOf(doc)[1]!.endpoints

  it('builds the URL with placeholders and required query parameters', () => {
    expect(exampleUrl(get!, 'https://db.example.com/')).toBe('https://db.example.com/api/v1/connections/<id>?verbose=<verbose>')
  })

  it('samples a body from its required fields', () => {
    expect(exampleBody(put!, doc)).toEqual({ name: '<name>' })
  })
})

describe('filterGroups', () => {
  const groups = endpointsOf(doc)
  it('keeps the endpoints matching every word, ignoring case and accents', () => {
    expect(filterGroups(groups, 'GET connéction').flatMap((g) => g.endpoints.map((e) => e.id))).toEqual(['get-api-v1-connections-id'])
    expect(filterGroups(groups, 'santé', (tag) => (tag === 'Health' ? 'Santé' : tag)).map((g) => g.tag)).toEqual(['Health'])
    expect(filterGroups(groups, '  ')).toHaveLength(3)
    expect(filterGroups(groups, 'nothing-like-this')).toEqual([])
  })
})
