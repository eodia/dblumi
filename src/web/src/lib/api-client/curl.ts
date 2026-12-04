// cURL command lines <-> request specs.

import { interpolate } from './interpolate'
import { defaultRequestSpec, type ApiRequestSpec, type KV, type MultipartField } from './types'

// ── Tokenizer ────────────────────────────────────────

/** Windows `cmd` copies (Chrome "Copy as cURL (cmd)") escape with `^` and continue lines with `^`. */
function undoCmdEscapes(cmd: string): string {
  if (!/\^\s*\n|\^"/.test(cmd)) return cmd
  return cmd.replace(/\^\s*\n/g, ' ').replace(/\^([\s\S])/g, '$1')
}

function ansiC(ch: string): string {
  switch (ch) {
    case 'n': return '\n'
    case 't': return '\t'
    case 'r': return '\r'
    case '0': return '\0'
    default: return ch
  }
}

/** A POSIX-shell-like split: quotes, backslash escapes, `$'…'` strings and line continuations. */
export function shellSplit(input: string): string[] {
  const s = undoCmdEscapes(input.replace(/\r\n?/g, '\n')).replace(/`\n/g, ' ')
  const out: string[] = []
  let cur = ''
  let inToken = false
  let i = 0
  while (i < s.length) {
    const c = s[i]!
    if (c === '\\') {
      const next = s[i + 1]
      if (next === '\n') { i += 2; continue }
      if (next !== undefined) { cur += next; inToken = true; i += 2; continue }
      i++
      continue
    }
    if (c === "'") {
      const end = s.indexOf("'", i + 1)
      cur += end < 0 ? s.slice(i + 1) : s.slice(i + 1, end)
      inToken = true
      i = end < 0 ? s.length : end + 1
      continue
    }
    if (c === '$' && s[i + 1] === "'") {
      i += 2
      while (i < s.length && s[i] !== "'") {
        if (s[i] === '\\' && i + 1 < s.length) { cur += ansiC(s[i + 1]!); i += 2 } else { cur += s[i]; i++ }
      }
      i++
      inToken = true
      continue
    }
    if (c === '"') {
      i++
      while (i < s.length && s[i] !== '"') {
        if (s[i] === '\\' && i + 1 < s.length) {
          const n = s[i + 1]!
          if (n === '\n') { i += 2; continue }
          cur += '"\\$`'.includes(n) ? n : '\\' + n
          i += 2
        } else {
          cur += s[i]
          i++
        }
      }
      i++
      inToken = true
      continue
    }
    if (/\s/.test(c)) {
      if (inToken) { out.push(cur); cur = ''; inToken = false }
      i++
      continue
    }
    cur += c
    inToken = true
    i++
  }
  if (inToken) out.push(cur)
  return out
}

// ── Parser ───────────────────────────────────────────

const SHORT_WITH_ARG = new Set(['X', 'H', 'd', 'F', 'u', 'A', 'b', 'e', 'o', 'm', 'x', 'w', 'c', 'E', 'T', 'r', 'y', 'Y', 'z', 'U', 'K', 'C', 'P', 'Q', 't'])
const LONG_WITH_ARG = new Set([
  'request', 'header', 'data', 'data-raw', 'data-binary', 'data-ascii', 'data-urlencode', 'json', 'form', 'form-string',
  'user', 'user-agent', 'cookie', 'referer', 'url', 'url-query', 'output', 'max-time', 'connect-timeout', 'proxy',
  'proxy-user', 'write-out', 'cookie-jar', 'cert', 'key', 'cacert', 'capath', 'retry', 'retry-delay', 'retry-max-time',
  'resolve', 'connect-to', 'range', 'upload-file', 'interface', 'limit-rate', 'max-redirs', 'oauth2-bearer',
  'cert-type', 'key-type', 'pass', 'dns-servers', 'config', 'trace', 'trace-ascii', 'stderr', 'request-target',
  'aws-sigv4', 'speed-limit', 'speed-time', 'local-port', 'max-filesize', 'netrc-file', 'proto', 'proto-redir',
  'tls-max', 'ciphers', 'expect100-timeout', 'happy-eyeballs-timeout-ms', 'keepalive-time', 'unix-socket',
])

type DataPart = { kind: 'raw' | 'urlencode'; value: string }

function encodeUrlencodePart(value: string): string {
  const eq = value.indexOf('=')
  if (eq < 0) return encodeURIComponent(value)
  const name = value.slice(0, eq)
  return (name ? name + '=' : '') + encodeURIComponent(value.slice(eq + 1))
}

function decodeForm(s: string): string {
  try {
    return decodeURIComponent(s.replace(/\+/g, ' '))
  } catch {
    return s
  }
}

/** `a=1&b=2` → fields (decoded). */
export function parseFormPairs(s: string): KV[] {
  return s
    .split('&')
    .filter((p) => p !== '')
    .map((p) => {
      const eq = p.indexOf('=')
      return eq < 0
        ? { name: decodeForm(p), value: '', enabled: true }
        : { name: decodeForm(p.slice(0, eq)), value: decodeForm(p.slice(eq + 1)), enabled: true }
    })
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

function looksLikeForm(s: string): boolean {
  return /^[^=&\s]+=[^&\s]*(&[^=&\s]+=[^&\s]*)*$/.test(s)
}

function parseFormField(spec: string, literal: boolean): MultipartField {
  const eq = spec.indexOf('=')
  const name = eq < 0 ? spec : spec.slice(0, eq)
  let value = eq < 0 ? '' : spec.slice(eq + 1)
  if (literal || !value.startsWith('@')) {
    return { name, value, enabled: true, type: 'text' }
  }
  value = value.slice(1)
  const parts = value.split(';')
  const path = parts[0] ?? ''
  const field: MultipartField = { name, value: '', enabled: true, type: 'file', fileName: path.split(/[\\/]/).pop() ?? path }
  for (const p of parts.slice(1)) {
    const [k, v] = p.split('=')
    if (k?.trim() === 'type' && v) field.contentType = v.trim()
    if (k?.trim() === 'filename' && v) field.fileName = v.trim().replace(/^"|"$/g, '')
  }
  return field
}

/** A short name for a request: `GET /users/{{id}}`. */
export function requestNameFromUrl(method: string, url: string): string {
  let path = url.replace(/^[a-z][a-z0-9+.-]*:\/\/[^/?#]*/i, '').replace(/[?#].*$/, '')
  if (!path || path === '/') {
    const host = url.replace(/^[a-z][a-z0-9+.-]*:\/\//i, '').replace(/[/?#].*$/, '')
    path = host || url
  }
  return `${method} ${path}`.slice(0, 200)
}

function headerIndex(headers: KV[], name: string): number {
  const n = name.toLowerCase()
  return headers.findIndex((h) => h.name.toLowerCase() === n)
}

/** Parses a cURL command line (bash, Windows cmd or PowerShell copies). */
export function parseCurl(cmd: string): { name: string; spec: ApiRequestSpec } {
  const tokens = shellSplit(cmd.trim())
  const first = tokens[0]
  if (!first || !/^curl(\.exe)?$/i.test(first.split(/[\\/]/).pop() ?? '')) {
    throw new Error('Commande cURL non reconnue : elle doit commencer par « curl ».')
  }
  const spec = defaultRequestSpec()
  let method: string | null = null
  let url: string | null = null
  let getMode = false
  let head = false
  let json = false
  const data: DataPart[] = []
  const form: MultipartField[] = []
  const query: KV[] = []
  let uploadFile: string | null = null
  let upload = false

  const addHeader = (line: string) => {
    const colon = line.indexOf(':')
    if (colon < 0) {
      // `-H "X-Empty;"` sends an empty header.
      const name = line.replace(/;$/, '').trim()
      if (name) spec.headers.push({ name, value: '', enabled: true })
      return
    }
    const name = line.slice(0, colon).trim()
    const value = line.slice(colon + 1).trim()
    if (name) spec.headers.push({ name, value, enabled: true })
  }

  for (let i = 1; i < tokens.length; i++) {
    const tok = tokens[i]!
    let opt: string | null = null
    let val: string | undefined
    if (tok.startsWith('--') && tok.length > 2) {
      const eq = tok.indexOf('=')
      if (eq > 0 && LONG_WITH_ARG.has(tok.slice(2, eq))) {
        opt = tok.slice(2, eq)
        val = tok.slice(eq + 1)
      } else {
        opt = tok.slice(2)
        if (LONG_WITH_ARG.has(opt)) val = tokens[++i]
      }
    } else if (tok.startsWith('-') && tok.length > 1) {
      // Short flags may be grouped (`-sSL`) and the last one may take an argument (`-sXPOST`).
      let j = 1
      while (j < tok.length) {
        const f = tok[j]!
        if (SHORT_WITH_ARG.has(f)) {
          opt = f
          val = j + 1 < tok.length ? tok.slice(j + 1) : tokens[++i]
          break
        }
        if (f === 'G') getMode = true
        else if (f === 'I') head = true
        else if (f === 'L') spec.settings.followRedirects = true
        j++
      }
      if (!opt) continue
    } else {
      if (url === null) url = tok
      continue
    }

    switch (opt) {
      case 'X': case 'request':
        if (val) method = val.toUpperCase()
        break
      case 'H': case 'header':
        if (val !== undefined) addHeader(val)
        break
      case 'd': case 'data': case 'data-binary': case 'data-ascii':
        // `@file`: the file's content, to pick again in the binary mode (`@-` is stdin).
        if (val !== undefined && val.startsWith('@') && val.length > 2) uploadFile = val.slice(1)
        else if (val !== undefined) data.push({ kind: 'raw', value: val })
        break
      case 'data-raw':
        if (val !== undefined) data.push({ kind: 'raw', value: val })
        break
      case 'T': case 'upload-file':
        if (val !== undefined && val !== '-' && val !== '.') { uploadFile = val; upload = true }
        break
      case 'json':
        if (val !== undefined) data.push({ kind: 'raw', value: val })
        json = true
        break
      case 'data-urlencode':
        if (val !== undefined) data.push({ kind: 'urlencode', value: val })
        break
      case 'F': case 'form':
        if (val !== undefined) form.push(parseFormField(val, false))
        break
      case 'form-string':
        if (val !== undefined) form.push(parseFormField(val, true))
        break
      case 'u': case 'user':
        if (val !== undefined) {
          const colon = val.indexOf(':')
          spec.auth = colon < 0
            ? { type: 'basic', username: val, password: '' }
            : { type: 'basic', username: val.slice(0, colon), password: val.slice(colon + 1) }
        }
        break
      case 'oauth2-bearer':
        if (val !== undefined) spec.auth = { type: 'bearer', token: val }
        break
      case 'A': case 'user-agent':
        if (val !== undefined) spec.headers.push({ name: 'User-Agent', value: val, enabled: true })
        break
      case 'b': case 'cookie':
        if (val !== undefined && val.includes('=')) spec.headers.push({ name: 'Cookie', value: val, enabled: true })
        break
      case 'e': case 'referer':
        if (val !== undefined) spec.headers.push({ name: 'Referer', value: val, enabled: true })
        break
      case 'url':
        if (val !== undefined) url = val
        break
      case 'url-query':
        if (val !== undefined) query.push(...parseFormPairs(encodeUrlencodePart(val)))
        break
      case 'm': case 'max-time': {
        const secs = Number(val)
        if (Number.isFinite(secs) && secs > 0) spec.settings.timeoutMs = Math.round(secs * 1000)
        break
      }
      case 'get': getMode = true; break
      case 'head': head = true; break
      case 'location': spec.settings.followRedirects = true; break
      default:
        break
    }
  }

  if (!url) throw new Error('Commande cURL incomplète : aucune URL trouvée.')
  spec.url = url
  spec.params = query

  const ctIdx = headerIndex(spec.headers, 'content-type')
  const contentType = ctIdx >= 0 ? spec.headers[ctIdx]!.value.toLowerCase() : ''
  const dropContentType = () => {
    const k = headerIndex(spec.headers, 'content-type')
    if (k >= 0) spec.headers.splice(k, 1)
  }

  if (form.length > 0) {
    spec.body = { mode: 'multipart', fields: form }
    dropContentType()
  } else if (uploadFile !== null && data.length === 0 && !getMode) {
    const fileName = uploadFile.split(/[\\/]/).pop() || uploadFile
    spec.body = { mode: 'binary', fileName, ...(contentType ? { contentType: spec.headers[ctIdx]!.value } : {}) }
    dropContentType()
  } else if (data.length > 0) {
    const joined = data.map((p) => (p.kind === 'urlencode' ? encodeUrlencodePart(p.value) : p.value)).join('&')
    if (getMode) {
      spec.params.push(...parseFormPairs(joined))
    } else if (json || contentType.includes('json') || (!contentType && looksLikeJson(joined))) {
      spec.body = { mode: 'json', content: joined }
      if (contentType === 'application/json' || contentType === '') dropContentType()
    } else if (contentType.includes('xml') || (!contentType && joined.trim().startsWith('<'))) {
      spec.body = { mode: 'xml', content: joined }
    } else if (contentType.includes('x-www-form-urlencoded') || (!contentType && looksLikeForm(joined))) {
      spec.body = { mode: 'form', fields: parseFormPairs(joined) }
      dropContentType()
    } else {
      spec.body = { mode: 'text', content: joined }
    }
  }

  const authIdx = headerIndex(spec.headers, 'authorization')
  if (authIdx >= 0 && spec.auth.type === 'inherit') {
    const m = /^Bearer\s+(.+)$/i.exec(spec.headers[authIdx]!.value)
    if (m) {
      spec.auth = { type: 'bearer', token: m[1]!.trim() }
      spec.headers.splice(authIdx, 1)
    }
  }

  const hasBody = spec.body.mode !== 'none'
  spec.method = method ?? (head ? 'HEAD' : getMode ? 'GET' : upload && spec.body.mode === 'binary' ? 'PUT' : hasBody ? 'POST' : 'GET')
  return { name: requestNameFromUrl(spec.method, spec.url), spec }
}

// ── Export ───────────────────────────────────────────

function q(s: string): string {
  if (s !== '' && /^[\w@%+=:,./-]+$/.test(s)) return s
  return "'" + s.replace(/'/g, "'\\''") + "'"
}

function appendQuery(url: string, pairs: [string, string][]): string {
  if (pairs.length === 0) return url
  const qs = pairs.map(([k, v]) => `${encodeURIComponent(k)}=${encodeURIComponent(v)}`).join('&')
  const hashIdx = url.indexOf('#')
  const base = hashIdx >= 0 ? url.slice(0, hashIdx) : url
  const hash = hashIdx >= 0 ? url.slice(hashIdx) : ''
  const sep = base.includes('?') ? (base.endsWith('?') || base.endsWith('&') ? '' : '&') : '?'
  return base + sep + qs + hash
}

/**
 * A bash cURL command for a request. With `vars`, `{{variables}}` are resolved; an `inherit` auth is
 * left out (resolve it beforehand to include it).
 */
export function toCurl(spec: ApiRequestSpec, vars?: Record<string, string>): string {
  const iv = (s: string) => (vars ? interpolate(s, vars) : s)
  const method = (spec.method || 'GET').toUpperCase()
  const queryPairs: [string, string][] = spec.params.filter((p) => p.enabled && p.name).map((p) => [iv(p.name), iv(p.value)])
  const auth = spec.auth
  if (auth.type === 'apikey' && auth.in === 'query' && auth.key) queryPairs.push([iv(auth.key), iv(auth.value)])
  const url = appendQuery(iv(spec.url), queryPairs)

  const parts: string[] = [method === 'HEAD' ? `curl -I ${q(url)}` : method === 'GET' ? `curl ${q(url)}` : `curl -X ${method} ${q(url)}`]
  const headers = spec.headers.filter((h) => h.enabled && h.name).map((h) => [iv(h.name), iv(h.value)] as [string, string])
  const has = (name: string) => headers.some(([n]) => n.toLowerCase() === name.toLowerCase())
  if (auth.type === 'bearer' && !has('authorization')) headers.push(['Authorization', `Bearer ${iv(auth.token)}`])
  if (auth.type === 'apikey' && auth.in === 'header' && auth.key) headers.push([iv(auth.key), iv(auth.value)])

  const body = spec.body
  const contentType = (ct: string) => {
    if (!has('content-type')) headers.push(['Content-Type', ct])
  }
  const bodyArgs: string[] = []
  switch (body.mode) {
    case 'json': contentType('application/json'); bodyArgs.push(`--data-raw ${q(iv(body.content))}`); break
    case 'text': contentType('text/plain'); bodyArgs.push(`--data-raw ${q(iv(body.content))}`); break
    case 'xml': contentType('application/xml'); bodyArgs.push(`--data-raw ${q(iv(body.content))}`); break
    case 'form':
      for (const f of body.fields.filter((f) => f.enabled && f.name)) bodyArgs.push(`--data-urlencode ${q(`${iv(f.name)}=${iv(f.value)}`)}`)
      break
    case 'multipart':
      for (const f of body.fields.filter((f) => f.enabled && f.name)) {
        if (f.type === 'file') {
          const type = f.contentType ? `;type=${f.contentType}` : ''
          bodyArgs.push(`-F ${q(`${iv(f.name)}=@${f.fileName || 'file'}${type}`)}`)
        } else {
          bodyArgs.push(`--form-string ${q(`${iv(f.name)}=${iv(f.value)}`)}`)
        }
      }
      break
    case 'graphql': {
      contentType('application/json')
      let variables: unknown = {}
      try {
        const v = iv(body.variables).trim()
        if (v) variables = JSON.parse(v)
      } catch {
        variables = {}
      }
      bodyArgs.push(`--data-raw ${q(JSON.stringify({ query: iv(body.query), variables }))}`)
      break
    }
    case 'binary':
      if (body.fileName || body.fileBase64) {
        contentType(body.contentType || 'application/octet-stream')
        bodyArgs.push(`--data-binary ${q(`@${body.fileName || 'file'}`)}`)
      }
      break
    default:
      break
  }

  for (const [n, v] of headers) parts.push(`-H ${q(`${n}: ${v}`)}`)
  if (auth.type === 'basic') parts.push(`-u ${q(`${iv(auth.username)}:${iv(auth.password)}`)}`)
  parts.push(...bodyArgs)
  if (spec.settings.timeoutMs) parts.push(`--max-time ${Math.max(1, Math.round(spec.settings.timeoutMs / 1000))}`)
  return parts.join(' \\\n  ')
}
