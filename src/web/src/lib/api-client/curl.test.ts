import { describe, it, expect } from 'vitest'
import { parseCurl, shellSplit, toCurl } from './curl'
import { defaultRequestSpec } from './types'

describe('shellSplit', () => {
  it('handles quotes, escapes and line continuations', () => {
    expect(shellSplit(`curl 'a b' "c \\"d\\"" e\\ f \\\n  $'g\\nh'`)).toEqual(['curl', 'a b', 'c "d"', 'e f', 'g\nh'])
  })
})

describe('parseCurl', () => {
  it('parses a bash command with headers and a JSON body', () => {
    const { name, spec } = parseCurl(`curl -X POST 'https://api.example.com/users?x=1' \\
      -H 'Content-Type: application/json' \\
      -H "Authorization: Bearer abc123" \\
      --data-raw '{"name":"Ada"}'`)
    expect(name).toBe('POST /users')
    expect(spec.method).toBe('POST')
    expect(spec.url).toBe('https://api.example.com/users?x=1')
    expect(spec.headers).toEqual([])
    expect(spec.auth).toEqual({ type: 'bearer', token: 'abc123' })
    expect(spec.body).toEqual({ mode: 'json', content: '{"name":"Ada"}' })
  })

  it('parses a Windows cmd copy (^ escapes and continuations)', () => {
    const cmd = 'curl ^"https://x.dev/a^" ^\n  -H ^"accept: */*^" ^\n  --data-raw ^"^{^\\^"a^\\^":1^}^"'
    const { spec } = parseCurl(cmd)
    expect(spec.url).toBe('https://x.dev/a')
    expect(spec.headers).toEqual([{ name: 'accept', value: '*/*', enabled: true }])
    expect(spec.body).toEqual({ mode: 'json', content: '{"a":1}' })
    expect(spec.method).toBe('POST')
  })

  it('handles form data, urlencode, -G, -u, -F and grouped flags', () => {
    const form = parseCurl('curl -sSL https://x.dev/login -d user=ada -d "pass=a%20b"')
    expect(form.spec.body).toEqual({ mode: 'form', fields: [{ name: 'user', value: 'ada', enabled: true }, { name: 'pass', value: 'a b', enabled: true }] })
    expect(form.spec.settings.followRedirects).toBe(true)

    const get = parseCurl('curl -G https://x.dev/search --data-urlencode "q=a b&c" -u ada:secret')
    expect(get.spec.method).toBe('GET')
    expect(get.spec.params).toEqual([{ name: 'q', value: 'a b&c', enabled: true }])
    expect(get.spec.auth).toEqual({ type: 'basic', username: 'ada', password: 'secret' })

    const multi = parseCurl('curl -XPUT --url https://x.dev/up -F "file=@/tmp/a.png;type=image/png" -F name=x -H "Content-Type: multipart/form-data"')
    expect(multi.spec.method).toBe('PUT')
    expect(multi.spec.headers).toEqual([])
    expect(multi.spec.body).toEqual({
      mode: 'multipart',
      fields: [
        { name: 'file', value: '', enabled: true, type: 'file', fileName: 'a.png', contentType: 'image/png' },
        { name: 'name', value: 'x', enabled: true, type: 'text' },
      ],
    })
  })

  it('keeps a text or xml body and a HEAD request', () => {
    expect(parseCurl('curl x.dev -d "hello world"').spec.body).toEqual({ mode: 'text', content: 'hello world' })
    expect(parseCurl("curl x.dev -H 'content-type: text/xml' -d '<a/>'").spec.body).toEqual({ mode: 'xml', content: '<a/>' })
    expect(parseCurl('curl -I https://x.dev').spec.method).toBe('HEAD')
  })

  it('rejects what is not a cURL command', () => {
    expect(() => parseCurl('wget https://x.dev')).toThrow(/cURL/)
    expect(() => parseCurl('curl -H "a: b"')).toThrow(/URL/)
  })
})

describe('toCurl', () => {
  it('exports a request with interpolation, auth and body', () => {
    const spec = {
      ...defaultRequestSpec(),
      method: 'POST',
      url: '{{base}}/items',
      params: [{ name: 'a b', value: '1', enabled: true }, { name: 'off', value: '2', enabled: false }],
      headers: [{ name: 'X-Id', value: "{{id}}'s", enabled: true }],
      auth: { type: 'bearer' as const, token: '{{tok}}' },
      body: { mode: 'json' as const, content: '{"a":1}' },
    }
    const cmd = toCurl(spec, { base: 'https://x.dev', id: 'o', tok: 't0k' })
    expect(cmd).toContain("curl -X POST 'https://x.dev/items?a%20b=1'")
    expect(cmd).toContain(`-H 'X-Id: o'\\''s'`)
    expect(cmd).toContain("-H 'Authorization: Bearer t0k'")
    expect(cmd).toContain("-H 'Content-Type: application/json'")
    expect(cmd).toContain(`--data-raw '{"a":1}'`)
  })

  it('round-trips through parseCurl', () => {
    const spec = {
      ...defaultRequestSpec(),
      method: 'PUT',
      url: 'https://x.dev/a',
      headers: [{ name: 'Accept', value: 'text/plain', enabled: true }],
      auth: { type: 'basic' as const, username: 'u', password: 'p:w' },
      body: { mode: 'form' as const, fields: [{ name: 'k', value: 'v w&x', enabled: true }] },
    }
    const back = parseCurl(toCurl(spec)).spec
    expect(back.method).toBe('PUT')
    expect(back.url).toBe(spec.url)
    expect(back.headers).toEqual(spec.headers)
    expect(back.auth).toEqual(spec.auth)
    expect(back.body).toEqual(spec.body)
  })
})
