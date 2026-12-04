import { describe, it, expect } from 'vitest'
import { parse as parseYaml } from 'yaml'
import type { ExportSource } from './export'
import { parseOpenApi } from './import'
import { inferSchema, parseJsonExample, splitUrl, toOpenApi, toOpenApiYaml } from './to-openapi'
import { buildDocModel, markdownToHtml, toHtml, toMarkdown } from './docgen'
import { defaultRequestSpec, defaultScopeSpec, type ApiRequestSpec } from './types'

const spec = (patch: Partial<ApiRequestSpec>): ApiRequestSpec => ({ ...defaultRequestSpec(), ...patch })

const source: ExportSource = {
  collection: {
    name: 'Pet store',
    baseUrl: 'https://api.example.com/v1',
    spec: {
      ...defaultScopeSpec('collection'),
      docs: 'The **pets** API.',
      auth: { type: 'bearer', token: '{{token}}' },
      vars: [
        { name: 'token', value: '', secret: true, enabled: true, hasValue: true },
        { name: 'tenant', value: 'acme', secret: false, enabled: true },
      ],
    },
  },
  folders: [{ id: 'f1', parentId: null, name: 'Pets', spec: { ...defaultScopeSpec('folder'), docs: 'Everything about pets.' }, sortOrder: 0 }],
  requests: [
    {
      folderId: 'f1', name: 'Get a pet', sortOrder: 0,
      spec: spec({ url: '{{baseUrl}}/pets/:id', params: [{ name: 'fields', value: 'name', enabled: true, description: 'Fields' }], vars: { pre: [{ name: 'id', value: '42', enabled: true }], post: [] }, docs: 'Returns a pet.' }),
    },
    {
      folderId: 'f1', name: 'Create a pet', sortOrder: 1,
      spec: spec({
        method: 'POST', url: '{{baseUrl}}/pets',
        headers: [{ name: 'X-Api-Key', value: 'sk_live_123', enabled: true }, { name: 'X-Tenant', value: '{{tenant}}', enabled: true }],
        body: { mode: 'json', content: '{"name":"Rex","age":3,"id":{{id}},"born":"2020-01-01T00:00:00Z","tags":["a"]}' },
      }),
    },
    { folderId: null, name: 'Health', sortOrder: 2, spec: spec({ url: 'https://status.example.com/health', auth: { type: 'none' } }) },
  ],
}

describe('toOpenApi', () => {
  it('splits URLs into servers, paths and parameters', () => {
    expect(splitUrl('{{baseUrl}}/pets/:id?x=1', () => 'https://a.b/v1')).toEqual({
      server: 'https://a.b/v1', serverVars: {}, path: '/pets/{id}', query: [{ name: 'x', value: '1', enabled: true }],
    })
    expect(splitUrl('{{host}}/a/{{id}}/', () => undefined)).toEqual({ server: '{host}', serverVars: { host: { default: '' } }, path: '/a/{id}', query: [] })
    expect(splitUrl('http://localhost:3000', () => undefined).path).toBe('/')
  })

  it('infers schemas from examples', () => {
    expect(inferSchema({ a: 1, b: 1.5, c: 'x', d: [true], e: null })).toEqual({
      type: 'object',
      properties: { a: { type: 'integer' }, b: { type: 'number' }, c: { type: 'string' }, d: { type: 'array', items: { type: 'boolean' } }, e: { nullable: true } },
    })
    expect(parseJsonExample('{"id": {{id}}, "n": "{{name}}"}')).toEqual({ ok: true, value: { id: null, n: '{{name}}' } })
  })

  it('exports a valid OpenAPI 3 document without secrets', () => {
    const doc = toOpenApi(source) as Record<string, any>
    expect(doc.openapi).toBe('3.0.3')
    expect(doc.servers).toEqual([{ url: 'https://api.example.com/v1' }, { url: 'https://status.example.com' }])
    expect(doc.security).toEqual([{ bearerAuth: [] }])
    expect(doc.tags).toEqual([{ name: 'Pets', description: 'Everything about pets.' }])
    const get = doc.paths['/pets/{id}'].get
    expect(get.parameters).toEqual([
      { name: 'id', in: 'path', required: true, schema: { type: 'string' }, example: '42' },
      { name: 'fields', in: 'query', required: false, schema: { type: 'string' }, description: 'Fields', example: 'name' },
    ])
    expect(get.description).toBe('Returns a pet.')
    const post = doc.paths['/pets'].post
    expect(post.parameters.map((p: any) => [p.name, p.example])).toEqual([['X-Api-Key', '••••••'], ['X-Tenant', '{{tenant}}']])
    expect(post.requestBody.content['application/json'].schema.properties.born).toEqual({ type: 'string', format: 'date-time' })
    expect(doc.paths['/health'].get.servers).toEqual([{ url: 'https://status.example.com' }])
    expect(doc.paths['/health'].get.security).toEqual([])
    expect(JSON.stringify(doc)).not.toContain('sk_live_123')

    // It round-trips through the importer.
    const back = parseOpenApi(toOpenApiYaml(source))
    expect(back.requests.map((r) => [r.spec.method, r.spec.url])).toEqual([
      ['GET', '{{baseUrl}}/pets/{{id}}'], ['POST', '{{baseUrl}}/pets'], ['GET', '{{baseUrl}}/health'],
    ])
    expect(parseYaml(toOpenApiYaml(source))).toEqual(doc)
  })
})

describe('docgen', () => {
  it('builds the sections and masks sensitive values', () => {
    const m = buildDocModel(source)
    expect(m.sections.map((s) => [s.name, s.requests.map((r) => r.name)])).toEqual([['Pets', ['Get a pet', 'Create a pet']]])
    expect(m.requests.map((r) => r.name)).toEqual(['Health'])
    expect(m.auth).toBe('Bearer {{token}}')
    expect(m.variables).toEqual([{ name: 'token', value: '', secret: true }, { name: 'tenant', value: 'acme', secret: false }])
    expect(m.sections[0]?.requests[1]?.headers[0]?.value).toBe('••••••')
  })

  it('writes Markdown', () => {
    const md = toMarkdown(source)
    expect(md).toMatch(/^# Pet store\n/)
    expect(md).toContain('## Pets')
    expect(md).toContain('### GET Get a pet')
    expect(md).toContain('`GET {{baseUrl}}/pets/:id`')
    expect(md).toContain('| `fields` | `name` | Fields |')
    expect(md).toContain('```json\n{"name":"Rex"')
    expect(md).not.toContain('sk_live_123')
  })

  it('writes a standalone, escaped HTML page', () => {
    const html = toHtml({ ...source, collection: { ...source.collection, name: '<script>x</script>' } }, { theme: 'dark' })
    expect(html).toMatch(/^<!doctype html>/)
    expect(html).toContain('<html lang="en" class="dark">')
    expect(html).toContain('&lt;script&gt;x&lt;/script&gt;')
    expect(html).not.toContain('<script>')
    expect(html).toContain('<p>The <strong>pets</strong> API.</p>')
    expect(html).not.toContain('sk_live_123')
  })

  it('renders a safe Markdown subset', () => {
    expect(markdownToHtml('# T\n\n- a `b`\n- [l](https://x.y)\n\n```\n<i>\n```\n\n[x](javascript:alert(1))')).toBe(
      '<h3>T</h3>\n<ul><li>a <code>b</code></li><li><a href="https://x.y" target="_blank" rel="noopener noreferrer">l</a></li></ul>\n<pre><code>&lt;i&gt;</code></pre>\n<p>[x](javascript:alert(1))</p>',
    )
  })
})
