import { describe, it, expect } from 'vitest'
import { evalExpr, parseAssertValue, runAsserts } from './asserts'
import type { ApiAssert, ScriptResponse } from './types'

const res: ScriptResponse = {
  status: 200,
  statusText: 'OK',
  headers: { 'Content-Type': 'application/json', 'X-Total': '42' },
  body: { items: [{ id: 7, name: 'Ada', tags: ['a', 'b'] }], empty: [], nothing: null, 'odd-key': true },
  responseTime: 120,
}

describe('evalExpr', () => {
  it('walks the response without eval', () => {
    expect(evalExpr('res.status', res)).toBe(200)
    expect(evalExpr('res.body.items[0].id', res)).toBe(7)
    expect(evalExpr("res.body.items[0]['name']", res)).toBe('Ada')
    expect(evalExpr('res.body.items[-1].tags.length', res)).toBe(2)
    expect(evalExpr('res.body["odd-key"]', res)).toBe(true)
    expect(evalExpr("res.headers['x-total']", res)).toBe('42')
    expect(evalExpr('res.responseTime', res)).toBe(120)
    expect(evalExpr('res.getStatus()', res)).toBe(200)
    expect(evalExpr('res.body.missing.deep', res)).toBeUndefined()
    expect(evalExpr('res.body.constructor', res)).toBeUndefined()
  })

  it('walks a JSON body kept as text, and reads variables', () => {
    expect(evalExpr('res.body.a', { ...res, body: '{"a":[1]}' })).toEqual([1])
    expect(evalExpr('token.length', res, { token: 'abc' })).toBe(3)
    expect(evalExpr('{{token}}', res, { token: 'abc' })).toBe('abc')
  })

  it('rejects invalid or unsupported expressions', () => {
    expect(() => evalExpr('res.body[', res)).toThrow(/invalide/)
    expect(() => evalExpr('window.alert', res)).toThrow(/prise en charge/)
  })
})

describe('parseAssertValue', () => {
  it('parses literals', () => {
    expect(parseAssertValue('200')).toBe(200)
    expect(parseAssertValue('"200"')).toBe('200')
    expect(parseAssertValue('true')).toBe(true)
    expect(parseAssertValue('null')).toBeNull()
    expect(parseAssertValue('[1, 2]')).toEqual([1, 2])
    expect(parseAssertValue('hello world')).toBe('hello world')
  })
})

describe('runAsserts', () => {
  const a = (expr: string, op: ApiAssert['op'], value = '', enabled = true): ApiAssert => ({ expr, op, value, enabled })

  it('evaluates each operator', () => {
    const results = runAsserts(
      [
        a('res.status', 'eq', '200'),
        a('res.headers.x-total', 'eq', '42'),
        a('res.status', 'neq', '404'),
        a('res.responseTime', 'lt', '500'),
        a('res.body.items', 'length', '1'),
        a('res.body.items[0].tags', 'contains', 'b'),
        a('res.body.items[0].name', 'matches', '/^ad/i'),
        a('res.body.items[0].name', 'startsWith', 'A'),
        a('res.body.empty', 'isEmpty'),
        a('res.body.nothing', 'isNull'),
        a('res.body.items', 'isArray'),
        a('res.body', 'isObject'),
        a('res.body.items[0].id', 'eq', '{{id}}'),
        a('res.status', 'eq', '500', false),
      ],
      res,
      { id: '7' },
    )
    expect(results).toHaveLength(13)
    expect(results.filter((r) => !r.passed)).toEqual([])
    expect(results[0]).toEqual({ name: 'res.status eq 200', passed: true })
  })

  it('reports failures with a reason', () => {
    const [eq, gt, bad] = runAsserts([a('res.status', 'eq', '201'), a('res.body.items', 'gt', '1'), a('res..x', 'isDefined')], res)
    expect(eq).toEqual({ name: 'res.status eq 201', passed: false, error: 'attendu 201, obtenu 200' })
    expect(gt?.passed).toBe(false)
    expect(bad?.error).toMatch(/invalide/)
  })
})
