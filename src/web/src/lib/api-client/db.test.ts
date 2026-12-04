import { afterEach, describe, it, expect, vi } from 'vitest'
import { SANDBOX_PARAMS, SANDBOX_RUNTIME } from './sandbox-runtime'
import { buildSandboxDocument } from './sandbox'
import { bindScriptParams, findScriptConnection, readScriptQuery, type ScriptDbResult } from './db'
import { createScriptHost, type RpcAnswer } from './script-host'
import type { Connection } from '@/api/connections'

type Out = { tests: { name: string; passed: boolean; error?: string }[]; logs: string[]; error?: string; runtimeVars: Record<string, string> }
type Rpc = (m: string, a: unknown) => Promise<unknown>

const sandbox = new Function(`${SANDBOX_RUNTIME}; return __dblumiSandbox`)() as (p: unknown, fn: unknown, rpc?: Rpc) => Promise<Out>
const rpcClient = new Function(`${SANDBOX_RUNTIME}; return __dblumiRpcClient`)() as (send: (c: unknown) => void) => {
  call: Rpc
  settle: (r: unknown) => void
}

const result = (rows: Record<string, unknown>[], extra: Partial<ScriptDbResult> = {}): ScriptDbResult => ({
  rows,
  columns: rows[0] ? Object.keys(rows[0]) : [],
  rowCount: rows.length,
  truncated: false,
  ...extra,
})

function run(code: string, rpc?: Rpc): Promise<Out> {
  const fn = new Function(...SANDBOX_PARAMS, `return (async () => {\n${code}\n})()`)
  const res = { status: 201, statusText: 'Created', headers: {}, body: { email: 'a@b.c' }, responseTime: 1 }
  return sandbox({ req: { method: 'POST', url: 'u', headers: {}, body: null }, res, vars: {}, envVars: {} }, fn, rpc)
}

describe('dblumi.db in the sandbox runtime', () => {
  it('queries through the RPC and exposes query() and one()', async () => {
    const calls: unknown[] = []
    const rpc: Rpc = async (m, a) => {
      calls.push([m, a])
      return (a as { sql: string }).sql.includes('none') ? result([]) : result([{ id: 1, email: 'a@b.c' }])
    }
    const out = await run(
      `const u = await dblumi.db.one('Recette', 'select * from users where email = $1', [res.body.email])
       test('user created', () => expect(u).to.not.equal(null))
       const r = await dblumi.db.query('Recette', 'select * from none', { database: 'other' })
       test('empty', () => { expect(r.rows).to.have.length(0); expect(r.rowCount).to.equal(0) })
       test('missing', async () => expect(await dblumi.db.one('Recette', 'select none')).to.equal(null))`,
      rpc,
    )
    expect(out.error).toBeUndefined()
    expect(out.tests.every((t) => t.passed)).toBe(true)
    expect(calls[0]).toEqual(['db.query', { connection: 'Recette', sql: 'select * from users where email = $1', params: ['a@b.c'], database: null }])
    expect(calls[1]).toEqual(['db.query', { connection: 'Recette', sql: 'select * from none', params: [], database: 'other' }])
  })

  it('reports query errors, bad arguments and truncation', async () => {
    const failing = await run(`await dblumi.db.query('X', 'drop table t')`, () => Promise.reject(new Error('Requête bloquée')))
    expect(failing.error).toBe('Requête bloquée')
    expect((await run(`await dblumi.db.query('X', 'select 1', 'a')`, async () => result([]))).error).toMatch(/tableau/)
    expect((await run(`await dblumi.db.query('', 'select 1')`, async () => result([]))).error).toMatch(/connexion/)
    expect((await run(`await dblumi.db.query('X', 'select 1')`)).error).toMatch(/pas disponible/)
    const big = await run(`await dblumi.db.query('X', 'select 1')`, async () => result([{ n: 1 }], { truncated: true }))
    expect(big.logs).toEqual(['[warn] dblumi.db.query : résultat tronqué aux 1 premières lignes.'])
  })

  it('pairs the answers with their calls', async () => {
    const sent: { id: number }[] = []
    const client = rpcClient((c) => sent.push(c as { id: number }))
    const a = client.call('db.query', 1)
    const b = client.call('db.query', 2)
    client.settle({ id: sent[1]!.id, ok: false, e: 'nope' })
    client.settle({ id: sent[0]!.id, ok: true, v: 'A' })
    client.settle({ id: 99, ok: true, v: 'ignored' })
    await expect(a).resolves.toBe('A')
    await expect(b).rejects.toThrow('nope')
  })
})

describe('sandbox document RPC', () => {
  it('relays dblumi.db calls worker → iframe → app and back', async () => {
    const html = buildSandboxDocument(
      { code: "const u = await dblumi.db.one('db', 'select $1', [7]); bru.setVar('n', u.n)", req: { method: 'GET', url: 'u', headers: {}, body: null }, vars: {}, envVars: {} },
      'n0nce',
    )
    const scripts = [...html.matchAll(/<script>([\s\S]*?)<\/script>/g)].map((m) => m[1]!)
    const rpcs: unknown[] = []
    const posted = await new Promise<Record<string, unknown>>((resolve) => {
      const listeners: ((ev: unknown) => void)[] = []
      const window = { addEventListener: (type: string, fn: (ev: unknown) => void) => { if (type === 'message') listeners.push(fn) } }
      const parent = {
        postMessage: (m: Record<string, unknown>) => {
          if (!m.rpc) return resolve(m)
          rpcs.push(m.rpc)
          const { id } = m.rpc as { id: number }
          const rpcResult: RpcAnswer = { id, ok: true, v: result([{ n: 7 }]) }
          setTimeout(() => listeners.forEach((fn) => fn({ source: parent, data: { nonce: m.nonce, rpcResult } })), 0)
        },
      }
      const blobs = new Map<string, string>()
      class Blob { text: string; constructor(parts: string[]) { this.text = parts.join('') } }
      const URL = { createObjectURL: (b: Blob) => { blobs.set('blob:0', b.text); return 'blob:0' }, revokeObjectURL: () => {} }
      class Worker {
        onmessage: ((ev: { data: unknown }) => void) | null = null
        inbox: ((ev: { data: unknown }) => void)[] = []
        constructor(url: string) {
          const post = (m: unknown) => setTimeout(() => this.onmessage?.({ data: structuredClone(m) }), 0)
          const listen = (_: string, fn: (ev: { data: unknown }) => void) => this.inbox.push(fn)
          setTimeout(() => new Function('postMessage', 'addEventListener', blobs.get(url)!)(post, listen), 0)
        }
        postMessage(m: unknown) { setTimeout(() => this.inbox.forEach((fn) => fn({ data: structuredClone(m) })), 0) }
        terminate() {}
      }
      new Function('window', 'parent', 'Worker', 'Blob', 'URL', scripts.join('\n;\n'))(window, parent, Worker, Blob, URL)
    })
    expect(rpcs).toEqual([{ id: 1, m: 'db.query', a: { connection: 'db', sql: 'select $1', params: [7], database: null } }])
    expect(posted.error).toBeUndefined()
    expect(posted.runtimeVars).toEqual({ n: '7' })
  })
})

describe('script host', () => {
  afterEach(() => { vi.useRealTimers() })

  it('answers db.query calls and refuses the others', async () => {
    const answers: RpcAnswer[] = []
    const db = vi.fn(async () => result([{ a: 1 }]))
    const host = createScriptHost({ timeoutMs: 1000, db, reply: (a) => answers.push(a), onTimeout: () => {} })
    host.handle({ id: 1, m: 'db.query', a: { connection: 'c', sql: 's', params: [1], database: 'd' } })
    host.handle({ id: 2, m: 'fs.read', a: {} })
    host.handle({ id: 3, m: 'db.query', a: { sql: 's' } })
    await vi.waitFor(() => expect(answers).toHaveLength(3))
    expect(db).toHaveBeenCalledWith({ connection: 'c', sql: 's', params: [1], database: 'd' }, expect.any(AbortSignal))
    expect(answers).toContainEqual({ id: 1, ok: true, v: result([{ a: 1 }]) })
    expect(answers.find((a) => a.id === 2)).toMatchObject({ ok: false })
    expect(answers.find((a) => a.id === 3)).toMatchObject({ ok: false })
    host.dispose()
  })

  it('pauses the script timeout while a query runs, within the DB budget', async () => {
    vi.useFakeTimers()
    const timeouts: string[] = []
    let release: (r: ScriptDbResult) => void = () => {}
    const db = () => new Promise<ScriptDbResult>((r) => { release = r })
    const answers: RpcAnswer[] = []
    const host = createScriptHost({ timeoutMs: 1000, dbTimeoutMs: 5000, db, reply: (a) => answers.push(a), onTimeout: (m) => timeouts.push(m) })
    vi.advanceTimersByTime(600)
    host.handle({ id: 1, m: 'db.query', a: { connection: 'c', sql: 's' } })
    vi.advanceTimersByTime(3000)
    expect(timeouts).toEqual([])
    release(result([]))
    await vi.advanceTimersByTimeAsync(0)
    expect(answers).toHaveLength(1)
    vi.advanceTimersByTime(399)
    expect(timeouts).toEqual([])
    vi.advanceTimersByTime(1)
    expect(timeouts).toEqual(['Délai dépassé (1000 ms) : le script a été interrompu.'])
    host.dispose()
  })

  it('kills a run whose queries exceed the DB budget and aborts them', () => {
    vi.useFakeTimers()
    const timeouts: string[] = []
    let signal: AbortSignal | undefined
    const db = (_: unknown, s: AbortSignal) => { signal = s; return new Promise<ScriptDbResult>(() => {}) }
    const host = createScriptHost({ timeoutMs: 1000, dbTimeoutMs: 5000, db, reply: () => {}, onTimeout: (m) => { timeouts.push(m); host.dispose() } })
    host.handle({ id: 1, m: 'db.query', a: { connection: 'c', sql: 's' } })
    vi.advanceTimersByTime(5000)
    expect(timeouts).toEqual(['Délai dépassé : les requêtes dblumi.db ont pris plus de 5 s, le script a été interrompu.'])
    expect(signal?.aborted).toBe(true)
  })
})

describe('db helpers', () => {
  const conn = (id: string, name: string): Connection => ({ id, name, driver: 'postgresql' } as Connection)

  it('finds a connection by id or by name, case-insensitively', () => {
    const list = [conn('id-1', 'Recette'), conn('id-2', 'Prod'), conn('id-3', 'prod')]
    expect(findScriptConnection(list, 'recette ').id).toBe('id-1')
    expect(findScriptConnection(list, 'id-2').id).toBe('id-2')
    expect(() => findScriptConnection(list, 'PROD')).toThrow(/Plusieurs/)
    expect(() => findScriptConnection(list, 'nope')).toThrow(/introuvable/)
  })

  it('binds $n parameters as literals, outside strings and comments', () => {
    expect(bindScriptParams('postgresql', "select * from t where a = $1 and b = $2 and c = '$1' -- $2\n and d = $1", ["o'k", 3]))
      .toBe("select * from t where a = 'o''k' and b = 3 and c = '$1' -- $2\n and d = 'o''k'")
    expect(bindScriptParams('postgresql', 'select $$ $1 $$, $1, $2, $3', [true, null, { a: 1 }])).toBe(`select $$ $1 $$, TRUE, NULL, '{"a":1}'`)
    expect(bindScriptParams('mssql', 'select $1, $2', [false, 'é'])).toBe("select 0, N'é'")
    expect(bindScriptParams('mysql', 'select $1', ['a\\b'])).toBe("select 'a\\\\b'")
    expect(bindScriptParams('mongodb', 'db.users.find({ email: $1, n: { $gt: $2 } })', ['a"b', 2])).toBe('db.users.find({ email: "a\\"b", n: { $gt: 2 } })')
    expect(bindScriptParams('postgresql', 'select 1', [])).toBe('select 1')
    expect(() => bindScriptParams('postgresql', 'select $2', [1])).toThrow(/\$2 absent/)
    expect(() => bindScriptParams('postgresql', 'select $1', [1, 2])).toThrow(/inutilisé : \$2/)
    expect(() => bindScriptParams('postgresql', 'select $1', [NaN])).toThrow(/invalide/)
  })

  async function* events(...list: { event: string; data: unknown }[]) { yield* list }

  it('reads the query stream, truncates and turns guardrails into errors', async () => {
    const rows = Array.from({ length: 5 }, (_, n) => ({ n }))
    const r = await readScriptQuery(events(
      { event: 'columns', data: [{ name: 'n', dataType: 'int' }] },
      { event: 'rows', data: rows.slice(0, 3) },
      { event: 'rows', data: rows.slice(3) },
      { event: 'done', data: { rowCount: 5, durationMs: 1 } },
    ), 4)
    expect(r).toEqual({ rows: rows.slice(0, 4), columns: ['n'], rowCount: 4, truncated: true })
    expect(await readScriptQuery(events({ event: 'done', data: { rowCount: 3 } }))).toEqual({ rows: [], columns: [], rowCount: 3, truncated: false })
    await expect(readScriptQuery(events({ event: '__http', data: { status: 422, body: { type: 'guardrail', message: 'DELETE sans WHERE' } } })))
      .rejects.toThrow(/garde-fous.*DELETE sans WHERE/)
    await expect(readScriptQuery(events({ event: 'error', data: { message: 'syntax error', detail: 'near x' } }))).rejects.toThrow('syntax error\nnear x')
    await expect(readScriptQuery(events())).rejects.toThrow(/interrompue/)
  })
})
