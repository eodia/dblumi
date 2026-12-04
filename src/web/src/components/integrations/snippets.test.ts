import { describe, expect, it } from 'vitest'
import { MCP_TOOLS } from './mcp-tools'
import { endpointsOf, type OpenApiDoc } from './openapi'
import { createdTokenSamples, endpointSamples, mcpSnippets, mcpToolSamples, shellQuote, toPython } from './snippets'
import { tokenStatus } from './token-status'

const doc: OpenApiDoc = {
  openapi: '3.0.3',
  info: { title: 'dblumi API', version: '1.0.0' },
  paths: {
    '/api/v1/query': {
      post: {
        tags: ['Query'],
        requestBody: { required: true, content: { 'application/json': { schema: { type: 'object' } } } },
        responses: { '200': { description: 'SSE', content: { 'text/event-stream': { schema: { type: 'string' } } } } },
      },
    },
    '/api/v1/connections/{id}': {
      get: { tags: ['Connections'], responses: { '200': { description: 'OK', content: { 'application/json': { schema: { type: 'object' } } } } } },
    },
    '/api/health': { get: { tags: ['Health'], security: [], responses: { '200': { description: 'OK', content: { 'application/json': {} } } } } },
  },
}
const [query, connection, health] = endpointsOf(doc).flatMap((g) => g.endpoints)
const code = (samples: { id: string; code: string }[], id: string) => samples.find((s) => s.id === id)!.code

describe('endpointSamples', () => {
  it('writes cURL with the token variable, the body and streaming for SSE', () => {
    const curl = code(endpointSamples(query!, doc, 'https://db.example.com/'), 'curl')
    expect(curl).toBe(
      [
        "curl -N -X POST 'https://db.example.com/api/v1/query' \\",
        '  -H "Authorization: Bearer $DBLUMI_TOKEN" \\',
        "  -H 'Content-Type: application/json' \\",
        `  -d '{\n  "connectionId": "<connectionId>",\n  "sql": "SELECT 1",\n  "limit": 100\n}'`,
      ].join('\n'),
    )
  })

  it('writes fetch and requests for a JSON GET with a path placeholder', () => {
    const samples = endpointSamples(connection!, doc, 'https://db.example.com')
    const js = code(samples, 'js')
    expect(js).toContain("fetch('https://db.example.com/api/v1/connections/<id>', {")
    expect(js).toContain('Authorization: `Bearer ${process.env.DBLUMI_TOKEN}`')
    expect(js).toContain('const data = await res.json()')
    expect(code(samples, 'python')).toBe(
      [
        'import os',
        'import requests',
        '',
        'res = requests.get(',
        '    "https://db.example.com/api/v1/connections/<id>",',
        `    headers={"Authorization": f"Bearer {os.environ['DBLUMI_TOKEN']}"},`,
        ')',
        'res.raise_for_status()',
        'print(res.json())',
      ].join('\n'),
    )
  })

  it('sends no token to a public endpoint', () => {
    const samples = endpointSamples(health!, doc, 'http://localhost:3300')
    for (const s of samples) expect(s.code).not.toContain('DBLUMI_TOKEN')
  })
})

describe('helpers', () => {
  it('quotes for the shell', () => {
    expect(shellQuote("it's")).toBe(`'it'\\''s'`)
  })

  it('writes Python literals', () => {
    expect(toPython({ a: true, b: [null, 1, 'x'], c: {} })).toBe('{\n    "a": True,\n    "b": [\n        None,\n        1,\n        "x",\n    ],\n    "c": {},\n}')
  })
})

describe('MCP snippets', () => {
  it('builds the client configurations for the /mcp endpoint', () => {
    const s = mcpSnippets('https://db.example.com/', 'dbl_abc')
    expect(s.url).toBe('https://db.example.com/mcp')
    expect(s.claudeCode).toBe('claude mcp add --transport http dblumi https://db.example.com/mcp --header "Authorization: Bearer dbl_abc"')
    expect(JSON.parse(s.vscode)).toEqual({
      servers: { dblumi: { type: 'http', url: 'https://db.example.com/mcp', headers: { Authorization: 'Bearer dbl_abc' } } },
    })
    expect(JSON.parse(s.cursor)).toEqual({ mcpServers: { dblumi: { url: 'https://db.example.com/mcp', headers: { Authorization: 'Bearer dbl_abc' } } } })
    const desktop = JSON.parse(s.claudeDesktop).mcpServers.dblumi
    expect(desktop.args).toContain('https://db.example.com/mcp')
    expect(desktop.env.DBLUMI_AUTH).toBe('Bearer dbl_abc')
    expect(mcpSnippets('https://db.example.com').claudeCode).toContain('Bearer dbl_…')
  })

  it('calls a tool with JSON-RPC and gives its input schema', () => {
    const run = MCP_TOOLS.find((t) => t.name === 'run_query')!
    const samples = mcpToolSamples(run, 'https://db.example.com')
    expect(code(samples, 'curl')).toContain('"method": "tools/call"')
    const schema = JSON.parse(code(samples, 'schema'))
    expect(schema.required).toEqual(['connectionId', 'sql'])
    expect(schema.properties.limit).toMatchObject({ type: 'integer', maximum: 1000, default: 100 })
  })

  it('shows the snippets matching the surfaces of a created token', () => {
    expect(createdTokenSamples('https://x', 'dbl_t', ['api']).map((s) => s.id)).toEqual(['curl'])
    const both = createdTokenSamples('https://x', 'dbl_t', ['api', 'mcp'])
    expect(both.map((s) => s.id)).toEqual(['curl', 'claude-code', 'claude-desktop', 'vscode', 'cursor', 'generic'])
    expect(both.every((s) => s.code.includes('dbl_t'))).toBe(true)
  })
})

describe('tokenStatus', () => {
  const now = Date.parse('2026-06-01T00:00:00Z')
  it('tells active, expiring and expired tokens apart', () => {
    expect(tokenStatus({ expired: false, expiresAt: null }, now)).toBe('active')
    expect(tokenStatus({ expired: false, expiresAt: '2026-07-01T00:00:00Z' }, now)).toBe('active')
    expect(tokenStatus({ expired: false, expiresAt: '2026-06-05T00:00:00Z' }, now)).toBe('expiring')
    expect(tokenStatus({ expired: false, expiresAt: '2026-05-31T00:00:00Z' }, now)).toBe('expired')
    expect(tokenStatus({ expired: true, expiresAt: null }, now)).toBe('expired')
  })
})
