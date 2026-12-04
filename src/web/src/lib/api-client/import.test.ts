import { describe, it, expect } from 'vitest'
import {
  bruToRequestItem,
  convertPostmanScript,
  detectAndParse,
  parseBruFiles,
  parseBrunoAssert,
  parseBrunoJson,
  parseInsomnia,
  parseOpenApi,
  parsePostman,
} from './import'
import { toBrunoJson, toPostman, type ExportSource } from './export'
import { defaultRequestSpec, defaultScopeSpec } from './types'

const postman = {
  info: { name: 'Shop', schema: 'https://schema.getpostman.com/json/collection/v2.1.0/collection.json' },
  auth: { type: 'bearer', bearer: [{ key: 'token', value: '{{token}}', type: 'string' }] },
  variable: [{ key: 'baseUrl', value: 'https://shop.dev' }, { key: 'pwd', value: 'x', type: 'secret' }],
  event: [{ listen: 'prerequest', script: { exec: ["pm.environment.set('t', Date.now())"] } }],
  item: [
    {
      name: 'Users',
      auth: { type: 'noauth' },
      item: [
        {
          name: 'Get user',
          request: {
            method: 'GET',
            header: [{ key: 'Accept', value: 'application/json' }, { key: 'X-Off', value: '1', disabled: true }],
            url: {
              raw: '{{baseUrl}}/users/:id?expand=true',
              host: ['{{baseUrl}}'],
              path: ['users', ':id'],
              query: [{ key: 'expand', value: 'true' }, { key: 'debug', value: '1', disabled: true }],
              variable: [{ key: 'id', value: '7' }],
            },
          },
          event: [{ listen: 'test', script: { exec: ['pm.test("ok", () => {', '  pm.response.to.have.status(200)', '  pm.expect(pm.response.json().id).to.eql(7)', '})'] } }],
        },
      ],
    },
    {
      name: 'Create order',
      request: {
        method: 'POST',
        url: '{{baseUrl}}/orders',
        body: { mode: 'raw', raw: '{"qty": 1}', options: { raw: { language: 'json' } } },
        auth: { type: 'apikey', apikey: [{ key: 'key', value: 'X-Key' }, { key: 'value', value: 'k' }, { key: 'in', value: 'query' }] },
      },
    },
    { name: 'Upload', request: { method: 'POST', url: 'https://shop.dev/up', body: { mode: 'formdata', formdata: [{ key: 'f', type: 'file', src: '/home/me/a.png' }, { key: 'n', value: 'x', type: 'text' }] } } },
  ],
}

describe('parsePostman', () => {
  it('maps folders, requests, auth, variables and scripts', () => {
    const b = parsePostman(postman)
    expect(b.name).toBe('Shop')
    expect(b.baseUrl).toBe('https://shop.dev')
    expect(b.spec?.auth).toEqual({ type: 'bearer', token: '{{token}}' })
    expect(b.spec?.vars).toEqual([
      { name: 'baseUrl', value: 'https://shop.dev', secret: false, enabled: true },
      { name: 'pwd', value: 'x', secret: true, enabled: true },
    ])
    expect(b.spec?.script.pre).toBe("bru.setEnvVar('t', Date.now())")
    expect(b.folders).toEqual([{ ref: 'pm1', parentRef: null, name: 'Users', spec: { ...defaultScopeSpec('folder'), auth: { type: 'none' } } }])

    const [get, order, upload] = b.requests
    expect(get?.folderRef).toBe('pm1')
    expect(get?.spec.url).toBe('{{baseUrl}}/users/{{id}}')
    expect(get?.spec.vars.pre).toEqual([{ name: 'id', value: '7', enabled: true }])
    expect(get?.spec.params).toEqual([{ name: 'expand', value: 'true', enabled: true }, { name: 'debug', value: '1', enabled: false }])
    expect(get?.spec.headers[1]).toEqual({ name: 'X-Off', value: '1', enabled: false })
    expect(get?.spec.auth).toEqual({ type: 'inherit' })
    expect(get?.spec.tests).toBe('test("ok", () => {\n  expect(res.status).to.equal(200)\n  expect(res.getBody().id).to.eql(7)\n})')

    expect(order?.folderRef).toBeNull()
    expect(order?.spec.body).toEqual({ mode: 'json', content: '{"qty": 1}' })
    expect(order?.spec.auth).toEqual({ type: 'apikey', key: 'X-Key', value: 'k', in: 'query' })
    expect(upload?.spec.body).toEqual({
      mode: 'multipart',
      fields: [
        { name: 'f', value: '', enabled: true, type: 'file', fileName: 'a.png' },
        { name: 'n', value: 'x', enabled: true, type: 'text' },
      ],
    })
  })

  it('reads v2.0 auth objects', () => {
    const b = parsePostman({ info: { name: 'Old', schema: 'https://schema.getpostman.com/json/collection/v2.0.0/collection.json' }, item: [{ name: 'r', request: { url: 'http://x', method: 'GET', auth: { type: 'basic', basic: { username: 'u', password: 'p' } } } }] })
    expect(b.requests[0]?.spec.auth).toEqual({ type: 'basic', username: 'u', password: 'p' })
  })

  it('rewrites the common pm calls', () => {
    expect(convertPostmanScript('pm.collectionVariables.set("a", pm.variables.get("b")); pm.response.code'))
      .toBe('bru.setVar("a", bru.getVar("b")); res.status')
  })
})

const openApiYaml = `
openapi: 3.0.3
info:
  title: Pets
servers:
  - url: https://{env}.pets.dev/v1
    variables:
      env: { default: api }
security:
  - bearer: []
components:
  securitySchemes:
    bearer: { type: http, scheme: bearer }
    key: { type: apiKey, in: header, name: X-Api-Key }
  schemas:
    Pet:
      type: object
      properties:
        id: { type: integer, readOnly: true }
        name: { type: string, example: Rex }
        born: { type: string, format: date }
        owner: { $ref: '#/components/schemas/Owner' }
    Owner:
      type: object
      properties:
        pets: { type: array, items: { $ref: '#/components/schemas/Pet' } }
paths:
  /pets/{petId}:
    parameters:
      - { name: petId, in: path, required: true, schema: { type: integer, example: 3 } }
    get:
      tags: [pets]
      summary: Get a pet
      parameters:
        - { name: fields, in: query, schema: { type: string } }
        - { name: X-Trace, in: header, schema: { type: string, default: t1 } }
    put:
      tags: [pets]
      operationId: updatePet
      security: [{ key: [] }]
      requestBody:
        content:
          application/json:
            schema: { $ref: '#/components/schemas/Pet' }
  /health:
    get:
      security: []
`

describe('parseOpenApi', () => {
  it('maps an OpenAPI 3 YAML document', () => {
    const b = parseOpenApi(openApiYaml)
    expect(b.name).toBe('Pets')
    expect(b.baseUrl).toBe('https://api.pets.dev/v1')
    expect(b.spec?.auth).toEqual({ type: 'bearer', token: '{{token}}' })
    expect(b.folders.map((f) => f.name)).toEqual(['pets'])
    const [get, put, health] = b.requests
    expect(get?.name).toBe('Get a pet')
    expect(get?.folderRef).toBe(b.folders[0]?.ref)
    expect(get?.spec.url).toBe('{{baseUrl}}/pets/{{petId}}')
    expect(get?.spec.vars.pre).toEqual([{ name: 'petId', value: '3', enabled: true }])
    expect(get?.spec.params).toEqual([{ name: 'fields', value: '', enabled: false }])
    expect(get?.spec.headers).toEqual([{ name: 'X-Trace', value: 't1', enabled: true }])
    expect(get?.spec.auth).toEqual({ type: 'inherit' })
    expect(put?.name).toBe('updatePet')
    expect(put?.spec.auth).toEqual({ type: 'apikey', key: 'X-Api-Key', value: '{{apiKey}}', in: 'header' })
    expect(JSON.parse(put?.spec.body.mode === 'json' ? put.spec.body.content : '')).toEqual({ name: 'Rex', born: '2024-01-01', owner: { pets: [] } })
    expect(health?.folderRef).toBeNull()
    expect(health?.spec.auth).toEqual({ type: 'none' })
  })

  it('maps a Swagger 2 JSON document', () => {
    const b = parseOpenApi(JSON.stringify({
      swagger: '2.0',
      info: { title: 'Old' },
      host: 'old.dev',
      basePath: '/api',
      schemes: ['http'],
      paths: {
        '/login': { post: { consumes: ['application/x-www-form-urlencoded'], parameters: [{ name: 'user', in: 'formData', type: 'string' }] } },
        '/items': { post: { parameters: [{ name: 'body', in: 'body', schema: { type: 'object', properties: { n: { type: 'number' } } } }] } },
      },
    }))
    expect(b.baseUrl).toBe('http://old.dev/api')
    expect(b.requests[0]?.spec.body).toEqual({ mode: 'form', fields: [{ name: 'user', value: '', enabled: true }] })
    expect(b.requests[1]?.spec.body).toEqual({ mode: 'json', content: '{\n  "n": 0\n}' })
  })

  it('rejects other documents', () => {
    expect(() => parseOpenApi('a: 1')).toThrow(/OpenAPI/)
  })
})

describe('Bruno', () => {
  it('maps Bruno assertions, dropping the unsupported operators', () => {
    expect(parseBrunoAssert('res.status', 'eq 200')).toEqual({ expr: 'res.status', op: 'eq', value: '200', enabled: true })
    expect(parseBrunoAssert('res.body', 'isJson')).toBeNull()
    expect(parseBrunoAssert('res.body.n', 'between 1, 3')).toBeNull()
    expect(parseBrunoAssert('res.body.ok', 'isTruthy', false)).toEqual({ expr: 'res.body.ok', op: 'isTruthy', value: '', enabled: false })
    expect(parseBrunoAssert('res.body.s', '"a b"')).toEqual({ expr: 'res.body.s', op: 'eq', value: '"a b"', enabled: true })
  })

  const requestBru = `meta {
  name: Create user
  type: http
  seq: 2
}

post {
  url: {{baseUrl}}/users/:org
  body: json
  auth: bearer
}

params:query {
  verbose: true
  ~debug: 1
}

params:path {
  org: acme
}

headers {
  Content-Type: application/json
  ~X-Off: no
}

auth:bearer {
  token: {{token}}
}

body:json {
  {
    "name": "Ada",
    "nested": {
      "a": 1
    }
  }
}

vars:pre-request {
  stamp: {{$timestamp}}
}

vars:post-response {
  userId: res.body.id
}

assert {
  res.status: eq 201
  ~res.body.id: isDefined
  res.body: isJson
}

script:pre-request {
  if (true) {
    bru.setVar("a", 1)
  }
}

tests {
  test("created", function () {
    expect(res.status).to.equal(201);
  });
}

docs {
  # Create
  Creates a user.
}
`

  it('parses a request .bru file', () => {
    const b = parseBruFiles([{ path: 'coll/users/create.bru', content: requestBru }])
    const r = b.requests[0]!
    expect(r.name).toBe('Create user')
    expect(r.spec.method).toBe('POST')
    expect(r.spec.url).toBe('{{baseUrl}}/users/{{org}}')
    expect(r.spec.params).toEqual([{ name: 'verbose', value: 'true', enabled: true }, { name: 'debug', value: '1', enabled: false }])
    expect(r.spec.vars.pre).toEqual([{ name: 'org', value: 'acme', enabled: true }, { name: 'stamp', value: '{{$timestamp}}', enabled: true }])
    expect(r.spec.vars.post).toEqual([{ name: 'userId', value: 'res.body.id', enabled: true }])
    expect(r.spec.headers).toEqual([{ name: 'Content-Type', value: 'application/json', enabled: true }, { name: 'X-Off', value: 'no', enabled: false }])
    expect(r.spec.auth).toEqual({ type: 'bearer', token: '{{token}}' })
    expect(r.spec.body).toEqual({ mode: 'json', content: '{\n  "name": "Ada",\n  "nested": {\n    "a": 1\n  }\n}' })
    expect(r.spec.asserts).toEqual([
      { expr: 'res.status', op: 'eq', value: '201', enabled: true },
      { expr: 'res.body.id', op: 'isDefined', value: '', enabled: false },
    ])
    expect(r.spec.script.pre).toBe('if (true) {\n  bru.setVar("a", 1)\n}')
    expect(r.spec.tests).toContain('expect(res.status).to.equal(201);')
    expect(r.spec.docs).toBe('# Create\nCreates a user.')
  })

  it('parses a Bruno folder with collection, folders and environments', () => {
    const files = [
      { path: 'my-api\\bruno.json', content: '{ "version": "1", "name": "My API", "type": "collection" }' },
      { path: 'my-api/collection.bru', content: 'headers {\n  X-App: dblumi\n}\n\nauth {\n  mode: basic\n}\n\nauth:basic {\n  username: u\n  password: p\n}\n\nvars:pre-request {\n  v: 1\n}\n' },
      { path: 'my-api/users/folder.bru', content: 'meta {\n  name: Les utilisateurs\n  seq: 1\n}\n\nauth {\n  mode: none\n}\n' },
      { path: 'my-api/users/admin/list.bru', content: 'meta {\n  name: List\n  seq: 1\n}\n\nget {\n  url: /admin\n  body: none\n  auth: inherit\n}\n' },
      { path: 'my-api/users/b.bru', content: 'meta {\n  name: B\n  seq: 2\n}\n\nget {\n  url: /b\n}\n' },
      { path: 'my-api/users/a.bru', content: 'meta {\n  name: A\n  seq: 1\n}\n\nput {\n  url: /a\n  body: formUrlEncoded\n}\n\nbody:form-urlencoded {\n  k: v\n  ~off: x\n}\n' },
      { path: 'my-api/up.bru', content: "meta {\n  name: Up\n}\n\npost {\n  url: /up\n  body: multipartForm\n}\n\nbody:multipart-form {\n  file: @file(img/a.png) @contentType(image/png)\n  note: '''\n    line 1\n    }\n  '''\n}\n" },
      { path: 'my-api/environments/Prod.bru', content: 'vars {\n  host: https://prod\n  ~old: 1\n}\nvars:secret [\n  token,\n  pwd\n]\n' },
      { path: 'my-api/environments/Dev.bru', content: 'vars {\n  host: http://localhost\n}\nvars:secret [ key ]\n' },
    ]
    const b = detectAndParse({ files })
    expect(b.name).toBe('My API')
    expect(b.spec?.headers).toEqual([{ name: 'X-App', value: 'dblumi', enabled: true }])
    expect(b.spec?.auth).toEqual({ type: 'basic', username: 'u', password: 'p' })
    expect(b.spec?.vars).toEqual([{ name: 'v', value: '1', secret: false, enabled: true }])
    expect(b.folders).toEqual([
      { ref: 'users', parentRef: null, name: 'Les utilisateurs', spec: { ...defaultScopeSpec('folder'), auth: { type: 'none' } } },
      { ref: 'users/admin', parentRef: 'users', name: 'admin' },
    ])
    expect(b.requests.map((r) => [r.name, r.folderRef])).toEqual([['Up', null], ['A', 'users'], ['B', 'users'], ['List', 'users/admin']])
    expect(b.requests[0]?.spec.body).toEqual({
      mode: 'multipart',
      fields: [
        { name: 'file', value: '', enabled: true, type: 'file', fileName: 'a.png', contentType: 'image/png' },
        { name: 'note', value: 'line 1\n}', enabled: true, type: 'text' },
      ],
    })
    expect(b.requests[1]?.spec.body).toEqual({ mode: 'form', fields: [{ name: 'k', value: 'v', enabled: true }, { name: 'off', value: 'x', enabled: false }] })
    expect(b.requests[2]?.spec.auth).toEqual({ type: 'inherit' })
    expect(b.environments).toEqual([
      {
        name: 'Prod',
        variables: [
          { name: 'host', value: 'https://prod', secret: false, enabled: true },
          { name: 'old', value: '1', secret: false, enabled: false },
          { name: 'token', value: '', secret: true, enabled: true },
          { name: 'pwd', value: '', secret: true, enabled: true },
        ],
      },
      { name: 'Dev', variables: [{ name: 'host', value: 'http://localhost', secret: false, enabled: true }, { name: 'key', value: '', secret: true, enabled: true }] },
    ])
  })

  it('ignores a .bru file that is not a request', () => {
    expect(bruToRequestItem('meta {\n  name: x\n}\n')).toBeNull()
  })

  it('parses a Bruno JSON export', () => {
    const b = parseBrunoJson({
      version: '1',
      name: 'Exported',
      items: [
        { type: 'http-request', name: 'Second', seq: 2, request: { method: 'GET', url: 'http://x/2', headers: [], params: [], body: { mode: 'none' }, auth: { mode: 'none' } } },
        {
          type: 'folder', name: 'F', items: [
            { type: 'graphql-request', name: 'Q', seq: 1, request: { method: 'POST', url: 'http://x/gql', body: { mode: 'graphql', graphql: { query: '{ a }', variables: '{}' } }, auth: { mode: 'inherit' }, assertions: [{ name: 'res.status', value: 'eq 200', enabled: true }] } },
          ],
        },
        { type: 'http-request', name: 'First', seq: 1, request: { method: 'GET', url: 'http://x/1?a=1', params: [{ name: 'a', value: '1', enabled: true, type: 'query' }], auth: { mode: 'apikey', apikey: { key: 'k', value: 'v', placement: 'queryparams' } } } },
      ],
      environments: [{ name: 'Local', variables: [{ name: 's', value: '', enabled: true, secret: true }] }],
      root: { request: { headers: [{ name: 'H', value: '1', enabled: true }], auth: { mode: 'bearer', bearer: { token: 't' } } }, docs: 'Doc' },
    })
    expect(b.spec?.headers).toEqual([{ name: 'H', value: '1', enabled: true }])
    expect(b.spec?.auth).toEqual({ type: 'bearer', token: 't' })
    expect(b.spec?.docs).toBe('Doc')
    expect(b.requests.map((r) => r.name)).toEqual(['First', 'Second', 'Q'])
    expect(b.requests[0]?.spec.url).toBe('http://x/1')
    expect(b.requests[0]?.spec.auth).toEqual({ type: 'apikey', key: 'k', value: 'v', in: 'query' })
    expect(b.requests[2]?.spec.body).toEqual({ mode: 'graphql', query: '{ a }', variables: '{}' })
    expect(b.requests[2]?.spec.asserts).toEqual([{ expr: 'res.status', op: 'eq', value: '200', enabled: true }])
    expect(b.environments[0]?.variables[0]?.secret).toBe(true)
  })
})

describe('parseInsomnia', () => {
  it('maps a v4 export', () => {
    const b = parseInsomnia({
      _type: 'export',
      __export_format: 4,
      resources: [
        { _id: 'wrk', _type: 'workspace', name: 'Ins' },
        { _id: 'env_base', _type: 'environment', parentId: 'wrk', name: 'Base', data: { base: 'http://x', nested: { k: 'v' } } },
        { _id: 'env_dev', _type: 'environment', parentId: 'env_base', name: 'Dev', data: { base: 'http://dev' } },
        { _id: 'fld_2', _type: 'request_group', parentId: 'fld_1', name: 'Child' },
        { _id: 'fld_1', _type: 'request_group', parentId: 'wrk', name: 'Parent' },
        {
          _id: 'req_1', _type: 'request', parentId: 'fld_2', name: 'R', method: 'post', url: '{{ _.base }}/a',
          body: { mimeType: 'application/json', text: '{"k": "{{ _.nested.k }}"}' },
          headers: [{ name: 'A', value: '1', disabled: true }],
          parameters: [{ name: 'q', value: '2' }],
          authentication: { type: 'bearer', token: 'tok' },
        },
      ],
    })
    expect(b.name).toBe('Ins')
    expect(b.spec?.vars).toEqual([
      { name: 'base', value: 'http://x', secret: false, enabled: true },
      { name: 'nested.k', value: 'v', secret: false, enabled: true },
    ])
    expect(b.environments).toEqual([{ name: 'Dev', variables: [{ name: 'base', value: 'http://dev', secret: false, enabled: true }] }])
    expect(b.folders).toEqual([{ ref: 'fld_1', parentRef: null, name: 'Parent' }, { ref: 'fld_2', parentRef: 'fld_1', name: 'Child' }])
    const r = b.requests[0]!
    expect(r.folderRef).toBe('fld_2')
    expect(r.spec.url).toBe('{{base}}/a')
    expect(r.spec.body).toEqual({ mode: 'json', content: '{"k": "{{nested.k}}"}' })
    expect(r.spec.headers).toEqual([{ name: 'A', value: '1', enabled: false }])
    expect(r.spec.params).toEqual([{ name: 'q', value: '2', enabled: true }])
    expect(r.spec.auth).toEqual({ type: 'bearer', token: 'tok' })
  })
})

describe('detectAndParse', () => {
  it('merges a Postman collection with its environment and recognizes cURL', () => {
    const env = { name: 'Prod', values: [{ key: 'token', value: 's', enabled: true, type: 'secret' }], _postman_variable_scope: 'environment' }
    const b = detectAndParse({ files: [{ path: 'c.json', content: JSON.stringify(postman) }, { path: 'e.json', content: JSON.stringify(env) }] })
    expect(b.requests).toHaveLength(3)
    expect(b.folders[0]?.ref).toBe('0:pm1')
    expect(b.requests[0]?.folderRef).toBe('0:pm1')
    expect(b.environments).toEqual([{ name: 'Prod', variables: [{ name: 'token', value: 's', secret: true, enabled: true }] }])

    const c = detectAndParse({ files: [{ path: 'x.txt', content: 'curl https://x.dev/ping' }] })
    expect(c.requests[0]?.name).toBe('GET /ping')
  })

  it('throws a clear error on unknown formats', () => {
    expect(() => detectAndParse({ files: [] })).toThrow('Aucun fichier à importer.')
    expect(() => detectAndParse({ files: [{ path: 'a.json', content: '{"hello": 1}' }] })).toThrow(/Format non reconnu \(a\.json\)/)
    expect(() => detectAndParse({ files: [{ path: 'a.txt', content: 'just text' }] })).toThrow(/Format non reconnu/)
  })
})

describe('export', () => {
  const source: ExportSource = {
    collection: {
      name: 'Round',
      baseUrl: 'https://r.dev',
      spec: { ...defaultScopeSpec('collection'), auth: { type: 'bearer', token: '{{t}}' }, vars: [{ name: 's', value: '', secret: true, enabled: true }] },
    },
    folders: [{ id: 'f1', parentId: null, name: 'Folder', spec: { ...defaultScopeSpec('folder'), headers: [{ name: 'X-F', value: '1', enabled: true }] }, sortOrder: 0 }],
    requests: [
      {
        folderId: 'f1',
        name: 'Get',
        sortOrder: 0,
        spec: {
          ...defaultRequestSpec(),
          url: '{{baseUrl}}/a',
          params: [{ name: 'q', value: '1', enabled: true }, { name: 'off', value: '2', enabled: false }],
          headers: [{ name: 'H', value: 'v', enabled: false }],
          asserts: [{ expr: 'res.status', op: 'eq', value: '200', enabled: true }, { expr: 'res.body', op: 'isObject', value: '', enabled: true }],
          vars: { pre: [], post: [{ name: 'id', value: 'res.body.id', enabled: true }] },
          script: { pre: 'bru.setVar("a", 1)', post: '' },
          tests: 'test("x", () => {})',
        },
      },
      {
        folderId: null,
        name: 'Post',
        spec: { ...defaultRequestSpec(), method: 'POST', url: '{{baseUrl}}/b', body: { mode: 'json', content: '{"a":1}' }, auth: { type: 'basic', username: 'u', password: 'p' } },
      },
    ],
    environments: [{ name: 'Env', variables: [{ name: 'k', value: 'v', secret: false, enabled: true }] }],
  }

  it('round-trips through the Bruno JSON format', () => {
    const b = parseBrunoJson(JSON.parse(JSON.stringify(toBrunoJson(source))))
    expect(b.name).toBe('Round')
    expect(b.spec?.auth).toEqual({ type: 'bearer', token: '{{t}}' })
    expect(b.spec?.vars.map((v) => v.name)).toEqual(['baseUrl', 's'])
    expect(b.folders[0]?.spec?.headers).toEqual([{ name: 'X-F', value: '1', enabled: true }])
    expect(b.requests[0]?.spec).toEqual(source.requests[0]?.spec)
    expect(b.requests[1]?.spec).toEqual(source.requests[1]?.spec)
    expect(b.environments).toEqual([{ name: 'Env', variables: [{ name: 'k', value: 'v', secret: false, enabled: true }] }])
  })

  it('round-trips through the Postman format', () => {
    const doc = toPostman(source)
    expect((doc.info as Record<string, unknown>).schema).toContain('v2.1.0')
    const b = parsePostman(JSON.parse(JSON.stringify(doc)))
    const get = b.requests[0]!.spec
    expect(get.url).toBe('{{baseUrl}}/a')
    expect(get.params).toEqual(source.requests[0]!.spec.params)
    expect(get.headers).toEqual([{ name: 'H', value: 'v', enabled: false }])
    expect(get.script.pre).toBe('bru.setVar("a", 1)')
    expect(get.tests).toBe('test("x", () => {})')
    expect(b.requests[1]?.spec.body).toEqual({ mode: 'json', content: '{"a":1}' })
    expect(b.requests[1]?.spec.auth).toEqual({ type: 'basic', username: 'u', password: 'p' })
    expect(b.baseUrl).toBe('https://r.dev')
  })
})
