import { describe, it, expect } from 'vitest'
import { parseOpenApi } from './import'
import { bodyHash, diffOpenApi, hashText, mergeRequest, withOpenApiSource } from './openapi-sync'
import { defaultRequestSpec, type ApiRequest, type ApiRequestSpec } from './types'

const doc = (paths: Record<string, unknown>) => ({ openapi: '3.0.3', info: { title: 'Pets' }, servers: [{ url: 'https://api.example.com' }], paths })

const v1 = doc({
  '/pets': {
    get: {
      operationId: 'listPets', summary: 'List pets', tags: ['pets'], description: 'All the pets.',
      parameters: [{ name: 'limit', in: 'query', example: 10 }],
    },
    post: {
      operationId: 'createPet', summary: 'Create a pet', tags: ['pets'],
      requestBody: { content: { 'application/json': { example: { name: 'Rex' } } } },
    },
  },
  '/pets/{id}': { delete: { operationId: 'deletePet', summary: 'Delete a pet', tags: ['pets'] } },
})

function asRequests(specs: { name: string; spec: ApiRequestSpec }[]): ApiRequest[] {
  return specs.map((r, i) => ({ id: `r${i}`, folderId: null, name: r.name, method: r.spec.method, url: r.spec.url, spec: r.spec, sortOrder: i, updatedAt: '' }))
}

describe('OpenAPI origins', () => {
  it('are recorded on the imported requests', () => {
    const b = parseOpenApi(v1)
    const list = b.requests[0]?.spec
    expect(list?.openapi).toEqual({
      key: 'GET /pets', operationId: 'listPets', params: ['limit'], headers: [], bodyHash: bodyHash(list!), docsHash: hashText('List pets\n\nAll the pets.'),
    })
    expect(b.requests[2]?.spec.openapi?.key).toBe('DELETE /pets/{id}')
  })

  it('records the source on the collection settings', () => {
    const b = withOpenApiSource(parseOpenApi(v1), { url: 'https://x/openapi.json' }, new Date('2026-01-02T03:04:05Z'))
    expect(b.spec?.openapi).toEqual({ url: 'https://x/openapi.json', importedAt: '2026-01-02T03:04:05.000Z' })
    expect(withOpenApiSource(parseOpenApi(v1), { fileName: 'pets.yaml' }).spec?.openapi?.fileName).toBe('pets.yaml')
  })
})

describe('mergeRequest', () => {
  const imported = parseOpenApi(v1).requests[0]!.spec

  it('keeps what the user owns and takes the new definition', () => {
    const current: ApiRequestSpec = {
      ...imported,
      params: [{ name: 'limit', value: '50', enabled: true }, { name: 'debug', value: '1', enabled: true }],
      headers: [{ name: 'X-Trace', value: 'on', enabled: true }],
      auth: { type: 'bearer', token: '{{token}}' },
      script: { pre: 'pre()', post: '' },
      tests: 'test()',
      asserts: [{ expr: 'res.status', op: 'eq', value: '200', enabled: true }],
      docs: 'My own notes',
    }
    const next = parseOpenApi(doc({
      '/pets': { get: { operationId: 'listPets', description: 'Updated.', parameters: [{ name: 'limit', in: 'query' }, { name: 'sort', in: 'query', description: 'Order' }] } },
    })).requests[0]!.spec
    const { spec, kept } = mergeRequest(current, next)
    expect(spec.params).toEqual([
      { name: 'limit', value: '50', enabled: true },
      { name: 'sort', value: '', enabled: false, description: 'Order' },
      { name: 'debug', value: '1', enabled: true },
    ])
    expect(spec.headers).toEqual([{ name: 'X-Trace', value: 'on', enabled: true }])
    expect(spec.auth).toEqual(current.auth)
    expect(spec.script.pre).toBe('pre()')
    expect(spec.tests).toBe('test()')
    expect(spec.asserts).toHaveLength(1)
    expect(spec.docs).toBe('My own notes')
    expect(kept).toEqual(['docs'])
    expect(spec.openapi).toEqual(next.openapi)
  })

  it('drops the parameters the document no longer has and updates unedited docs and bodies', () => {
    const post = parseOpenApi(v1).requests[1]!.spec
    const next = parseOpenApi(doc({
      '/pets': { post: { operationId: 'createPet', description: 'New docs', requestBody: { content: { 'application/json': { example: { name: 'Rex', age: 3 } } } } } },
    })).requests[0]!.spec
    const { spec, kept } = mergeRequest({ ...post, params: [{ name: 'old', value: '', enabled: true }, { name: 'mine', value: '', enabled: true }], openapi: { ...post.openapi!, params: ['old'] } }, next)
    expect(spec.params).toEqual([{ name: 'mine', value: '', enabled: true }])
    expect(spec.body).toEqual(next.body)
    expect(spec.docs).toBe('New docs')
    expect(kept).toEqual([])

    const edited = mergeRequest({ ...post, body: { mode: 'json', content: '{"name":"Mine"}' } }, next)
    expect(edited.spec.body).toEqual({ mode: 'json', content: '{"name":"Mine"}' })
    expect(edited.kept).toEqual(['body'])
  })
})

describe('diffOpenApi', () => {
  it('reports added, changed, removed and unchanged operations', () => {
    const requests = asRequests(parseOpenApi(v1).requests)
    requests.push(...asRequests([{ name: 'Mine', spec: { ...defaultRequestSpec(), url: '{{baseUrl}}/other' } }]).map((r) => ({ ...r, id: 'mine' })))
    const v2 = doc({
      '/pets': {
        get: { operationId: 'listPets', summary: 'List pets', tags: ['pets'], description: 'All the pets.', parameters: [{ name: 'limit', in: 'query', example: 10 }] },
        post: { operationId: 'createPet', summary: 'Create a pet', tags: ['pets'], requestBody: { content: { 'application/json': { example: { name: 'Rex', age: 1 } } } } },
      },
      '/owners': { get: { operationId: 'listOwners', summary: 'List owners', tags: ['owners'] } },
    })
    const plan = diffOpenApi({ requests, folders: [] }, parseOpenApi(v2))
    expect(plan.unchanged).toBe(1)
    expect(plan.added.map((a) => [a.key, a.folderName])).toEqual([['GET /owners', 'owners']])
    expect(plan.changed.map((c) => [c.requestId, c.fields])).toEqual([['r1', ['body']]])
    expect(plan.removed.map((r) => r.key)).toEqual(['DELETE /pets/{id}'])
    expect(plan.adopted).toEqual([])
  })

  it('follows a moved path by its operationId and adopts requests imported without origin', () => {
    const imported = parseOpenApi(v1).requests
    const legacy = imported.map((r) => {
      const { openapi: _, ...spec } = r.spec
      return { ...r, spec }
    })
    const requests = asRequests(legacy)
    const plan = diffOpenApi({ requests, folders: [] }, parseOpenApi(v1))
    expect(plan.added).toEqual([])
    expect(plan.removed).toEqual([])
    expect(plan.adopted.map((a) => a.requestId)).toEqual(['r0', 'r1', 'r2'])
    expect(plan.adopted[0]?.spec.openapi?.key).toBe('GET /pets')

    const moved = doc({ '/animals/{id}': { delete: { operationId: 'deletePet', summary: 'Delete a pet' } } })
    const plan2 = diffOpenApi({ requests: asRequests(imported), folders: [] }, parseOpenApi(moved))
    expect(plan2.changed.map((c) => [c.requestId, c.fields])).toEqual([['r2', ['url']]])
    expect(plan2.removed.map((r) => r.requestId)).toEqual(['r0', 'r1'])
  })
})
