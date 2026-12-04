/**
 * The code snippets of the documentation: cURL, JavaScript and Python for an endpoint, and the
 * MCP client configurations. The token never appears in clear unless one is given (right after
 * its creation): `$DBLUMI_TOKEN` in a shell, the environment in code, `dbl_…` in a config file.
 */
import { inputSchemaOf, mcpUrl, type McpTool } from './mcp-tools'
import { exampleBody, exampleUrl, type Endpoint, type OpenApiDoc } from './openapi'

export interface Sample {
  readonly id: string
  readonly label: string
  readonly code: string
  /** Where it goes: a file name, a terminal. */
  readonly file?: string
}

export const TOKEN_ENV = 'DBLUMI_TOKEN'
export const TOKEN_PLACEHOLDER = 'dbl_…'

const trim = (origin: string) => origin.replace(/\/+$/, '')

/** A text inside single quotes, as a POSIX shell reads it. */
export const shellQuote = (text: string) => `'${text.replace(/'/g, `'\\''`)}'`

/** A JSON value written as a Python literal (True, False, None), indented like `json.dumps(…, indent=4)`. */
export function toPython(value: unknown, indent = 0): string {
  const pad = (n: number) => ' '.repeat(n)
  if (value === null || value === undefined) return 'None'
  if (value === true) return 'True'
  if (value === false) return 'False'
  if (typeof value === 'number') return Number.isFinite(value) ? String(value) : 'None'
  if (typeof value === 'string') return JSON.stringify(value)
  if (Array.isArray(value)) {
    if (!value.length) return '[]'
    return `[\n${value.map((v) => `${pad(indent + 4)}${toPython(v, indent + 4)}`).join(',\n')},\n${pad(indent)}]`
  }
  const entries = Object.entries(value as Record<string, unknown>)
  if (!entries.length) return '{}'
  return `{\n${entries.map(([k, v]) => `${pad(indent + 4)}${JSON.stringify(k)}: ${toPython(v, indent + 4)}`).join(',\n')},\n${pad(indent)}}`
}

/** What the success answer carries, to read it the right way. */
function successType(e: Endpoint): 'json' | 'stream' | 'text' | 'none' {
  const ok = e.responses.find((r) => r.status.startsWith('2'))
  if (!ok || ok.status === '204') return 'none'
  if (ok.contentType === 'text/event-stream') return 'stream'
  if (ok.contentType && ok.contentType !== 'application/json') return 'text'
  return ok.contentType ? 'json' : 'none'
}

export function endpointSamples(e: Endpoint, doc: OpenApiDoc, origin: string): Sample[] {
  const url = exampleUrl(e, origin)
  const method = e.method.toUpperCase()
  const body = e.method === 'get' || e.method === 'delete' ? undefined : exampleBody(e, doc)
  const json = body === undefined ? null : JSON.stringify(body, null, 2)
  const answer = successType(e)

  const curl = [
    `curl${answer === 'stream' ? ' -N' : ''}${e.method === 'get' ? '' : ` -X ${method}`} ${shellQuote(url)}`,
    ...(e.public ? [] : [`  -H "Authorization: Bearer $${TOKEN_ENV}"`]),
    ...(json ? [`  -H 'Content-Type: application/json'`, `  -d ${shellQuote(json)}`] : []),
  ].join(' \\\n')

  const headers = [
    ...(e.public ? [] : [`    Authorization: \`Bearer \${process.env.${TOKEN_ENV}}\`,`]),
    ...(json ? ["    'Content-Type': 'application/json',"] : []),
  ]
  const read = answer === 'json' ? 'const data = await res.json()' : answer === 'none' ? null : 'const text = await res.text()'
  const js = [
    `const res = await fetch('${url.replace(/'/g, "\\'")}', {`,
    `  method: '${method}',`,
    ...(headers.length ? ['  headers: {', ...headers, '  },'] : []),
    ...(json ? [`  body: JSON.stringify(${json.replace(/\n/g, '\n  ')}),`] : []),
    '})',
    'if (!res.ok) throw new Error((await res.json()).title ?? res.statusText)',
    ...(read ? [read] : []),
  ].join('\n')

  const args = [
    `    ${JSON.stringify(url)},`,
    ...(e.public ? [] : [`    headers={"Authorization": f"Bearer {os.environ['${TOKEN_ENV}']}"},`]),
    ...(body !== undefined ? [`    json=${toPython(body, 4)},`] : []),
    ...(answer === 'stream' ? ['    stream=True,'] : []),
  ]
  const python = [
    ...(e.public ? [] : ['import os']),
    'import requests',
    '',
    `res = requests.${e.method}(`,
    ...args,
    ')',
    'res.raise_for_status()',
    ...(answer === 'json' ? ['print(res.json())'] : answer === 'stream' ? ['for line in res.iter_lines():', '    print(line.decode())'] : answer === 'text' ? ['print(res.text)'] : []),
  ].join('\n')

  return [
    { id: 'curl', label: 'cURL', code: curl },
    { id: 'js', label: 'JavaScript', code: js },
    { id: 'python', label: 'Python', code: python },
  ]
}

/** First calls: who am I, then the connections the token can reach. */
export function startSamples(origin: string): Sample[] {
  const base = `${trim(origin)}/api/v1`
  return [
    {
      id: 'curl',
      label: 'cURL',
      code: [
        `export ${TOKEN_ENV}=${TOKEN_PLACEHOLDER}`,
        '',
        '# Who am I? Checks the token',
        `curl ${shellQuote(`${base}/auth/me`)} \\`,
        `  -H "Authorization: Bearer $${TOKEN_ENV}"`,
        '',
        '# The connections the token can use',
        `curl ${shellQuote(`${base}/connections`)} \\`,
        `  -H "Authorization: Bearer $${TOKEN_ENV}"`,
      ].join('\n'),
    },
    {
      id: 'js',
      label: 'JavaScript',
      code: [
        'const dblumi = async (path, init = {}) => {',
        `  const res = await fetch('${base}' + path, {`,
        '    ...init,',
        '    headers: {',
        `      Authorization: \`Bearer \${process.env.${TOKEN_ENV}}\`,`,
        "      'Content-Type': 'application/json',",
        '    },',
        '  })',
        '  if (!res.ok) throw new Error((await res.json()).title ?? res.statusText)',
        '  return res.status === 204 ? null : res.json()',
        '}',
        '',
        "const me = await dblumi('/auth/me')",
        "const { connections } = await dblumi('/connections')",
      ].join('\n'),
    },
    {
      id: 'python',
      label: 'Python',
      code: [
        'import os',
        'import requests',
        '',
        'session = requests.Session()',
        `session.headers["Authorization"] = f"Bearer {os.environ['${TOKEN_ENV}']}"`,
        `BASE = ${JSON.stringify(base)}`,
        '',
        'me = session.get(f"{BASE}/auth/me").json()',
        'connections = session.get(f"{BASE}/connections").json()["connections"]',
      ].join('\n'),
    },
  ]
}

/** Ready-to-paste MCP client configurations for `token` (a placeholder in the documentation). */
export function mcpSnippets(origin: string, token: string = TOKEN_PLACEHOLDER) {
  const url = mcpUrl(origin)
  const auth = `Bearer ${token}`
  const json = (v: unknown) => JSON.stringify(v, null, 2)
  return {
    url,
    claudeCode: `claude mcp add --transport http dblumi ${url} --header "Authorization: ${auth}"`,
    claudeDesktop: json({
      mcpServers: {
        dblumi: {
          command: 'npx',
          args: ['-y', 'mcp-remote', url, '--header', 'Authorization:${DBLUMI_AUTH}'],
          env: { DBLUMI_AUTH: auth },
        },
      },
    }),
    vscode: json({ servers: { dblumi: { type: 'http', url, headers: { Authorization: auth } } } }),
    cursor: json({ mcpServers: { dblumi: { url, headers: { Authorization: auth } } } }),
    json: json({ mcpServers: { dblumi: { type: 'http', url, headers: { Authorization: auth } } } }),
  }
}

export function mcpClientSamples(origin: string, token: string = TOKEN_PLACEHOLDER): Sample[] {
  const s = mcpSnippets(origin, token)
  return [
    { id: 'claude-code', label: 'Claude Code', code: s.claudeCode, file: 'Terminal' },
    { id: 'claude-desktop', label: 'Claude Desktop', code: s.claudeDesktop, file: 'claude_desktop_config.json' },
    { id: 'vscode', label: 'VS Code', code: s.vscode, file: '.vscode/mcp.json' },
    { id: 'cursor', label: 'Cursor', code: s.cursor, file: '.cursor/mcp.json' },
    { id: 'generic', label: 'HTTP', code: s.json, file: 'mcp.json' },
  ]
}

/** A JSON-RPC `tools/call` with cURL, its arguments, and the tool's input schema. */
export function mcpToolSamples(tool: McpTool, origin: string): Sample[] {
  const call = { jsonrpc: '2.0', id: 1, method: 'tools/call', params: { name: tool.name, arguments: tool.example } }
  return [
    {
      id: 'curl',
      label: 'cURL',
      code: [
        `curl -X POST ${shellQuote(mcpUrl(origin))} \\`,
        `  -H "Authorization: Bearer $${TOKEN_ENV}" \\`,
        "  -H 'Content-Type: application/json' \\",
        "  -H 'Accept: application/json, text/event-stream' \\",
        `  -d ${shellQuote(JSON.stringify(call, null, 2))}`,
      ].join('\n'),
    },
    { id: 'arguments', label: 'arguments', code: JSON.stringify(tool.example, null, 2) },
    { id: 'schema', label: 'inputSchema', code: JSON.stringify(inputSchemaOf(tool), null, 2) },
  ]
}

/** `tools/list` with cURL: what any client asks first. */
export function mcpListSample(origin: string): Sample {
  return {
    id: 'list',
    label: 'tools/list',
    code: [
      `curl -X POST ${shellQuote(mcpUrl(origin))} \\`,
      `  -H "Authorization: Bearer $${TOKEN_ENV}" \\`,
      "  -H 'Content-Type: application/json' \\",
      `  -d '{"jsonrpc": "2.0", "id": 1, "method": "tools/list"}'`,
    ].join('\n'),
  }
}

/** Shown once, right after a token is created: the snippets with the real token in them. */
export function createdTokenSamples(origin: string, token: string, surfaces: readonly string[]): Sample[] {
  const out: Sample[] = []
  if (surfaces.includes('api')) {
    out.push({
      id: 'curl',
      label: 'cURL',
      file: 'Terminal',
      code: [`export ${TOKEN_ENV}=${token}`, `curl ${shellQuote(`${trim(origin)}/api/v1/auth/me`)} \\`, `  -H "Authorization: Bearer $${TOKEN_ENV}"`].join('\n'),
    })
  }
  if (surfaces.includes('mcp')) out.push(...mcpClientSamples(origin, token))
  return out
}
