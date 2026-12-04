import { describe, it, expect } from 'vitest'
import { SANDBOX_PARAMS, SANDBOX_RUNTIME } from './sandbox-runtime'
import { SANDBOX_CSP, buildSandboxDocument, runScript, sanitizeResult } from './sandbox'
import type { ScriptRequest, ScriptResponse } from './types'

type Payload = { req: ScriptRequest; res?: ScriptResponse | null; vars: Record<string, string>; envVars: Record<string, string> }
type Result = {
  req: ScriptRequest
  runtimeVars: Record<string, string>
  envVars: Record<string, string>
  tests: { name: string; passed: boolean; error?: string }[]
  logs: string[]
  error?: string
}

// The runtime is plain JavaScript injected in the iframe: evaluated here directly.
const sandbox = new Function(`${SANDBOX_RUNTIME}; return __dblumiSandbox`)() as (p: Payload, fn: unknown) => Promise<Result>

function run(code: string, payload: Partial<Payload> = {}): Promise<Result> {
  const fn = new Function(...SANDBOX_PARAMS, `return (async () => {\n${code}\n})()`)
  return sandbox({ req: { method: 'GET', url: 'http://x.dev', headers: {}, body: null }, vars: {}, envVars: {}, ...payload }, fn)
}

const res: ScriptResponse = { status: 201, statusText: 'Created', headers: { 'Content-Type': 'application/json' }, body: { id: 5, tags: ['a'] }, responseTime: 33 }

describe('sandbox runtime', () => {
  it("runs Postman's pm API: variables, environment, request and response", async () => {
    const token = { status: 200, statusText: 'OK', headers: { 'Content-Type': 'application/json' }, body: { access_token: 'xyz', expires_in: 3600 }, responseTime: 9 }
    const out = await run(
      `pm.globals.set("appBearer", JSON.parse(pm.response.text()).access_token)
       pm.environment.set('exp', pm.response.json().expires_in)
       pm.collectionVariables.set('seen', pm.variables.get('base') + '/' + pm.response.headers.get('content-type'))
       pm.request.headers.upsert({ key: 'X-A', value: '1' })
       pm.test('ok', () => { pm.response.to.have.status(200); pm.response.to.be.ok; pm.expect(pm.response.code).to.eql(200) })
       pm.test('ko', () => pm.response.to.have.header('X-Missing'))`,
      { res: token, vars: { base: 'b' }, envVars: { exp: '0' } },
    )
    expect(out.error).toBeUndefined()
    expect(out.runtimeVars).toEqual({ appBearer: 'xyz', seen: 'b/application/json' })
    expect(out.envVars).toEqual({ exp: '3600' })
    expect(out.req.headers).toEqual({ 'X-A': '1' })
    expect(out.tests.map((t) => [t.name, t.passed])).toEqual([['ok', true], ['ko', false]])
  })

  it('exposes its own dblumi API on the same variables', async () => {
    const out = await run(
      `dblumi.vars.set('token', dblumi.response.body.id); dblumi.env.set('e', dblumi.vars.get('base') + bru.getVar('token'))
       dblumi.request.setHeader('X-T', dblumi.interpolate('{{token}}'))
       dblumi.test('created', () => dblumi.expect(dblumi.response.status).to.equal(201))`,
      { res, vars: { base: 'b' }, envVars: {} },
    )
    expect(out.error).toBeUndefined()
    expect(out.runtimeVars).toEqual({ token: '5' })
    expect(out.envVars).toEqual({ e: 'b5' })
    expect(out.req.headers).toEqual({ 'X-T': '5' })
    expect(out.tests).toEqual([{ name: 'created', passed: true }])
  })

  it("exposes the runner's iteration, iteration 0 of 1 outside the runner", async () => {
    const code = "dblumi.vars.set('it', dblumi.iteration.index + '/' + dblumi.iteration.count + ':' + (dblumi.iteration.data.email || '-'))"
    const iteration = { index: 2, count: 5, data: { email: 'a@b.c' } }
    expect((await run(code, { iteration } as Partial<Payload>)).runtimeVars).toEqual({ it: '2/5:a@b.c' })
    expect((await run(code)).runtimeVars).toEqual({ it: '0/1:-' })
  })

  it('explains that the response only exists after it, in a pre-request script', async () => {
    expect((await run("dblumi.vars.set('t', dblumi.response.body.token)")).error).toMatch(/dblumi\.response n'existe qu'après la réponse/)
    expect((await run('pm.response.json()')).error).toMatch(/pm\.response n'existe/)
  })

  it('says pm.sendRequest is not available', async () => {
    expect((await run('pm.sendRequest("http://x")')).error).toMatch(/not available/)
  })
  it('lets a pre-request script change the request and the variables', async () => {
    const out = await run(
      `req.setUrl(req.getUrl() + '/a'); req.setMethod('post'); req.setHeader('X-Token', bru.getVar('tok'));
       req.setBody({ n: 1 }); bru.setVar('next', 42); bru.setEnvVar('env', 'e2'); console.log('hello', { a: 1 })`,
      { vars: { tok: 'abc' }, envVars: { env: 'e1', other: 'o' } },
    )
    expect(out.error).toBeUndefined()
    expect(out.req).toEqual({ method: 'POST', url: 'http://x.dev/a', headers: { 'X-Token': 'abc' }, body: { n: 1 } })
    expect(out.runtimeVars).toEqual({ next: '42' })
    expect(out.envVars).toEqual({ env: 'e2', other: 'o' })
    expect(out.logs).toEqual(['hello {\n  "a": 1\n}'])
  })

  it('runs tests with a chai-like expect, async ones included', async () => {
    const out = await run(
      `test('status', () => { expect(res.status).to.equal(201); expect(res.getStatus()).to.be.a('number') })
       test('body', async () => {
         await bru.sleep(1)
         expect(res.getBody()).to.have.property('id', 5)
         expect(res.body).to.have.property('tags').that.has.length(1)
         expect(res.body.tags).to.include('a').and.not.include('b')
         expect(res.getHeader('content-type')).to.match(/json/)
         expect(res.body).to.eql({ id: 5, tags: ['a'] })
         expect(null).to.be.null; expect(true).to.be.true; expect(1).to.be.ok; expect(undefined).to.be.undefined
         expect(res.responseTime).to.be.below(100).and.above(1)
         expect([]).to.be.empty; expect('abc').to.have.lengthOf(3); expect(2).to.be.oneOf([1, 2])
       })
       test('fails', () => { expect(res.status).to.equal(200) })
       test('not', () => { expect(1).not.to.equal(1) })`,
      { res },
    )
    expect(out.error).toBeUndefined()
    expect(out.tests).toEqual([
      { name: 'status', passed: true },
      { name: 'body', passed: true },
      { name: 'fails', passed: false, error: 'expected 201 to equal 200' },
      { name: 'not', passed: false, error: 'expected 1 to not equal 1' },
    ])
  })

  it('reports a thrown error with the tests run so far', async () => {
    const out = await run(`test('a', () => {}); throw new TypeError('boom')`)
    expect(out.error).toBe('TypeError: boom')
    expect(out.tests).toEqual([{ name: 'a', passed: true }])
  })
})

describe('sandbox document', () => {
  const baseReq = { method: 'GET', url: 'u', headers: {}, body: null }
  const scriptsOf = (html: string) => [...html.matchAll(/<script>([\s\S]*?)<\/script>/g)].map((m) => m[1]!)

  // Runs the iframe scripts with fake browser globals; `worker` = a fake Worker constructor (or undefined).
  function runDocument(html: string, worker?: unknown): Promise<Record<string, unknown>> {
    return new Promise((resolve) => {
      const window = { addEventListener: () => {} }
      const parent = { postMessage: (m: Record<string, unknown>) => resolve(m) }
      const blobs = new Map<string, string>()
      class FakeBlob {
        text: string
        constructor(parts: string[]) { this.text = parts.join('') }
      }
      const url = {
        createObjectURL: (b: FakeBlob) => { const id = `blob:${blobs.size}`; blobs.set(id, b.text); return id },
        revokeObjectURL: () => {},
      }
      const Worker = typeof worker === 'function' ? (worker as (s: Map<string, string>) => unknown)(blobs) : undefined
      new Function('window', 'parent', 'Worker', 'Blob', 'URL', scriptsOf(html).join('\n;\n'))(window, parent, Worker, FakeBlob, url)
    })
  }

  // A Worker running its Blob source with `new Function`, posting its messages back asynchronously.
  const fakeWorker = (blobs: Map<string, string>) =>
    class {
      onmessage: ((ev: { data: unknown }) => void) | null = null
      onerror: ((ev: { message: string }) => void) | null = null
      terminated = false
      constructor(url: string) {
        const src = blobs.get(url)!
        setTimeout(() => {
          const post = (m: unknown) => { if (!this.terminated) this.onmessage?.({ data: structuredClone(m) }) }
          new Function('postMessage', src)(post)
        }, 0)
      }
      terminate() { this.terminated = true }
    }

  it('runs end to end in a worker and posts the result with the nonce', async () => {
    const html = buildSandboxDocument(
      { code: "bru.setVar('x', '</script><!-- ' + req.getUrl()); test('t', () => expect(1).to.equal(1))", req: { ...baseReq, url: 'u</script>' }, vars: {}, envVars: {} },
      'n0nce',
    )
    expect(scriptsOf(html)).toHaveLength(3)
    expect(html).toContain(`content="${SANDBOX_CSP}"`)
    expect(SANDBOX_CSP).not.toMatch(/connect-src/)
    const posted = await runDocument(html, fakeWorker)
    expect(posted.nonce).toBe('n0nce')
    expect(posted.runtimeVars).toEqual({ x: '</script><!-- u</script>' })
    expect(posted.tests).toEqual([{ name: 't', passed: true }])
  })

  it('reports script errors from the worker', async () => {
    const html = buildSandboxDocument({ code: "throw new TypeError('boom')", req: baseReq, vars: {}, envVars: { e: '1' } }, 'n')
    const posted = await runDocument(html, fakeWorker)
    expect(posted.error).toBe('TypeError: boom')
    expect(posted.envVars).toEqual({ e: '1' })
  })

  it('falls back to the iframe when workers are unavailable or fail to load', async () => {
    const html = buildSandboxDocument({ code: "bru.setVar('a', 1)", req: baseReq, vars: {}, envVars: {} }, 'n')
    expect((await runDocument(html)).runtimeVars).toEqual({ a: '1' })
    const throwing = () => class { constructor() { throw new Error('blocked') } }
    expect((await runDocument(html, throwing)).runtimeVars).toEqual({ a: '1' })
    const failing = () =>
      class {
        onerror: ((ev: { message: string; preventDefault: () => void }) => void) | null = null
        constructor() { setTimeout(() => this.onerror?.({ message: 'load failed', preventDefault: () => {} }), 0) }
        terminate() {}
      }
    expect((await runDocument(html, failing)).runtimeVars).toEqual({ a: '1' })
  })

  it('compiles the user code in the iframe, so a syntax error is reported', () => {
    const html = buildSandboxDocument({ code: 'this is not js', req: baseReq, vars: {}, envVars: {} }, 'n')
    expect(() => new Function(scriptsOf(html)[1]!)).toThrow(SyntaxError)
    expect(html).toContain('__compileError')
  })

  it('coerces the iframe answer', () => {
    const req = { method: 'GET', url: 'u', headers: {}, body: null }
    const out = sanitizeResult({ req: 'x', runtimeVars: { a: 1, b: null }, tests: [{ name: 't', passed: 'yes' }, 3], logs: [1], error: 'e' }, { req, envVars: { e: '1' } })
    expect(out).toEqual({ req, runtimeVars: { a: '1' }, envVars: { e: '1' }, tests: [{ name: 't', passed: false }], logs: ['1'], error: 'e' })
  })

  it('does nothing for an empty script and needs a browser otherwise', async () => {
    const req = { method: 'GET', url: 'u', headers: {}, body: null }
    expect(await runScript({ code: '  ', phase: 'pre', req, vars: {}, envVars: {} })).toEqual({ req, runtimeVars: {}, envVars: {}, tests: [], logs: [] })
    expect((await runScript({ code: 'x', phase: 'pre', req, vars: {}, envVars: {} })).error).toMatch(/navigateur/)
  })
})
