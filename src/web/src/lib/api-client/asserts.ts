// Response assertions, evaluated client-side with a small path evaluator (no eval).

import { interpolate } from './interpolate'
import { UNARY_ASSERT_OPS, type ApiAssert, type AssertOp, type ScriptResponse, type TestResult } from './types'

const FORBIDDEN = new Set(['__proto__', 'constructor', 'prototype'])

function maybeJson(x: unknown): unknown {
  if (typeof x !== 'string') return x
  const t = x.trim()
  if (!/^[[{]/.test(t)) return x
  try {
    return JSON.parse(t) as unknown
  } catch {
    return x
  }
}

function getProp(obj: unknown, key: string, caseInsensitive: boolean): unknown {
  if (obj === null || obj === undefined || FORBIDDEN.has(key)) return undefined
  if (typeof obj === 'string') {
    if (key === 'length') return obj.length
    const i = Number(key)
    return Number.isInteger(i) ? obj[i < 0 ? obj.length + i : i] : undefined
  }
  if (Array.isArray(obj)) {
    if (key === 'length') return obj.length
    const i = Number(key)
    if (Number.isInteger(i)) return obj[i < 0 ? obj.length + i : i]
    return undefined
  }
  if (typeof obj === 'object') {
    const rec = obj as Record<string, unknown>
    if (Object.prototype.hasOwnProperty.call(rec, key)) return rec[key]
    if (caseInsensitive) {
      const lower = key.toLowerCase()
      const found = Object.keys(rec).find((k) => k.toLowerCase() === lower)
      return found === undefined ? undefined : rec[found]
    }
  }
  return undefined
}

/** `res.body.items[0]['x-y']` → ['res', 'body', 'items', '0', 'x-y'] (throws on a syntax error). */
export function parsePath(expr: string): string[] {
  const s = expr.trim()
  const root = /^[A-Za-z_$][\w$]*/.exec(s)
  if (!root) throw new Error(`Expression invalide : ${expr}`)
  const keys = [root[0]]
  let i = root[0].length
  while (i < s.length) {
    const rest = s.slice(i)
    let m: RegExpExecArray | null
    if ((m = /^\s*\.\s*([A-Za-z_$][\w$-]*|\d+)/.exec(rest))) {
      keys.push(m[1]!)
    } else if ((m = /^\s*\[\s*(-?\d+)\s*\]/.exec(rest))) {
      keys.push(m[1]!)
    } else if ((m = /^\s*\[\s*'((?:[^'\\]|\\.)*)'\s*\]/.exec(rest)) || (m = /^\s*\[\s*"((?:[^"\\]|\\.)*)"\s*\]/.exec(rest))) {
      keys.push(m[1]!.replace(/\\(.)/g, '$1'))
    } else if ((m = /^\s*\(\s*\)/.exec(rest))) {
      // `res.getStatus()`-like getters are mapped onto their property.
      const last = keys.pop()!
      const getter = /^get([A-Z]\w*)$/.exec(last)
      if (!getter) throw new Error(`Expression invalide : ${expr}`)
      const prop = getter[1]!
      keys.push(prop.charAt(0).toLowerCase() + prop.slice(1))
    } else if (/^\s*$/.test(rest)) {
      break
    } else {
      throw new Error(`Expression invalide : ${expr}`)
    }
    i += m[0].length
  }
  return keys
}

/**
 * Evaluates `res.status`, `res.body.a[0].b`, `res.headers['x-total']`, `res.responseTime`, a variable
 * name (`token`, `token.length`) or a `{{variable}}`.
 */
export function evalExpr(expr: string, res: ScriptResponse, vars: Record<string, string> = {}): unknown {
  const t = expr.trim()
  if (/^\{\{[^{}]+\}\}$/.test(t)) return interpolate(t, vars)
  const [root, ...keys] = parsePath(t)
  let cur: unknown
  if (root === 'res') {
    cur = res
  } else if (Object.prototype.hasOwnProperty.call(vars, root!)) {
    cur = vars[root!]
  } else {
    throw new Error(`Expression non prise en charge : ${expr}`)
  }
  let parent: string | undefined = root
  for (const [idx, key] of keys.entries()) {
    const headers = root === 'res' && idx === 1 && parent === 'headers'
    // A JSON body (or variable) kept as text is still walked into.
    if (typeof cur === 'string' && key !== 'length' && !/^-?\d+$/.test(key)) cur = maybeJson(cur)
    cur = getProp(cur, key, headers)
    parent = key
  }
  return cur
}

/** `200` → 200, `"x"` → 'x', `true`, `null`, `[1,2]`; anything else stays a string. */
export function parseAssertValue(raw: string): unknown {
  const t = raw.trim()
  if (t === '') return ''
  if (/^-?\d+(\.\d+)?([eE][+-]?\d+)?$/.test(t)) return Number(t)
  if (t === 'true') return true
  if (t === 'false') return false
  if (t === 'null') return null
  if (t === 'undefined') return undefined
  if (t.length >= 2 && ((t.startsWith('"') && t.endsWith('"')) || (t.startsWith("'") && t.endsWith("'")))) {
    if (t.startsWith('"')) {
      try {
        return JSON.parse(t) as unknown
      } catch {
        return t.slice(1, -1)
      }
    }
    return t.slice(1, -1)
  }
  if (/^[[{]/.test(t)) {
    try {
      return JSON.parse(t) as unknown
    } catch {
      return t
    }
  }
  return t
}

export function deepEqual(a: unknown, b: unknown): boolean {
  if (Object.is(a, b)) return true
  if (typeof a !== 'object' || typeof b !== 'object' || a === null || b === null) return false
  if (Array.isArray(a) !== Array.isArray(b)) return false
  if (Array.isArray(a) && Array.isArray(b)) {
    return a.length === b.length && a.every((x, i) => deepEqual(x, b[i]))
  }
  const ra = a as Record<string, unknown>
  const rb = b as Record<string, unknown>
  const ka = Object.keys(ra)
  const kb = Object.keys(rb)
  return ka.length === kb.length && ka.every((k) => Object.prototype.hasOwnProperty.call(rb, k) && deepEqual(ra[k], rb[k]))
}

function looseEqual(a: unknown, b: unknown): boolean {
  if (deepEqual(a, b)) return true
  const prim = (x: unknown) => typeof x === 'string' || typeof x === 'number' || typeof x === 'boolean'
  return prim(a) && prim(b) && String(a) === String(b)
}

function fmt(x: unknown): string {
  if (x === undefined) return 'undefined'
  if (typeof x === 'string') return JSON.stringify(x)
  try {
    const s = JSON.stringify(x)
    return s.length > 200 ? s.slice(0, 200) + '…' : s
  } catch {
    return String(x)
  }
}

function toRegExp(raw: string): RegExp {
  const m = /^\/(.*)\/([a-z]*)$/s.exec(raw)
  try {
    return m ? new RegExp(m[1]!, m[2]) : new RegExp(raw)
  } catch {
    throw new Error(`Expression régulière invalide : ${raw}`)
  }
}

function sizeOf(x: unknown): number | undefined {
  if (typeof x === 'string' || Array.isArray(x)) return x.length
  if (x && typeof x === 'object') return Object.keys(x).length
  return undefined
}

function isEmptyValue(x: unknown): boolean {
  if (x === null || x === undefined || x === '') return true
  if (Array.isArray(x)) return x.length === 0
  if (typeof x === 'object') return Object.keys(x).length === 0
  return false
}

function containsValue(actual: unknown, expected: unknown): boolean {
  if (typeof actual === 'string') return actual.includes(String(expected))
  if (Array.isArray(actual)) return actual.some((x) => looseEqual(x, expected))
  if (actual && typeof actual === 'object') return Object.prototype.hasOwnProperty.call(actual, String(expected))
  return false
}

/** Returns null when the assertion holds, else the reason (in French). */
export function checkAssert(op: AssertOp, actual: unknown, rawValue: string): string | null {
  const expected = parseAssertValue(rawValue)
  const got = `obtenu ${fmt(actual)}`
  const num = (x: unknown) => (typeof x === 'number' ? x : typeof x === 'string' && x.trim() !== '' ? Number(x) : NaN)
  switch (op) {
    case 'eq': return looseEqual(actual, expected) ? null : `attendu ${fmt(expected)}, ${got}`
    case 'neq': return !looseEqual(actual, expected) ? null : `attendu une valeur différente de ${fmt(expected)}`
    case 'gt': case 'gte': case 'lt': case 'lte': {
      const a = num(actual)
      const b = num(expected)
      if (Number.isNaN(a) || Number.isNaN(b)) return `comparaison numérique impossible (${fmt(actual)}, ${fmt(expected)})`
      const ok = op === 'gt' ? a > b : op === 'gte' ? a >= b : op === 'lt' ? a < b : a <= b
      const sign = { gt: '>', gte: '≥', lt: '<', lte: '≤' }[op]
      return ok ? null : `attendu ${sign} ${b}, ${got}`
    }
    case 'contains': return containsValue(actual, expected) ? null : `attendu contenant ${fmt(expected)}, ${got}`
    case 'notContains': return !containsValue(actual, expected) ? null : `attendu ne contenant pas ${fmt(expected)}, ${got}`
    case 'matches': {
      const pattern = typeof expected === 'string' ? expected : rawValue.trim()
      return toRegExp(pattern).test(String(actual)) ? null : `attendu correspondant à ${pattern}, ${got}`
    }
    case 'startsWith':
      return typeof actual === 'string' && actual.startsWith(String(expected)) ? null : `attendu commençant par ${fmt(String(expected))}, ${got}`
    case 'endsWith':
      return typeof actual === 'string' && actual.endsWith(String(expected)) ? null : `attendu finissant par ${fmt(String(expected))}, ${got}`
    case 'length': {
      const n = sizeOf(actual)
      return n !== undefined && n === num(expected) ? null : `longueur attendue ${fmt(expected)}, obtenue ${n === undefined ? 'aucune' : n}`
    }
    case 'isDefined': return actual !== undefined ? null : 'valeur indéfinie'
    case 'isUndefined': return actual === undefined ? null : `attendu undefined, ${got}`
    case 'isNull': return actual === null ? null : `attendu null, ${got}`
    case 'isTruthy': return actual ? null : `attendu une valeur vraie, ${got}`
    case 'isFalsy': return !actual ? null : `attendu une valeur fausse, ${got}`
    case 'isNumber': return typeof actual === 'number' && !Number.isNaN(actual) ? null : `attendu un nombre, ${got}`
    case 'isString': return typeof actual === 'string' ? null : `attendu une chaîne, ${got}`
    case 'isBoolean': return typeof actual === 'boolean' ? null : `attendu un booléen, ${got}`
    case 'isArray': return Array.isArray(actual) ? null : `attendu un tableau, ${got}`
    case 'isObject': return actual !== null && typeof actual === 'object' && !Array.isArray(actual) ? null : `attendu un objet, ${got}`
    case 'isEmpty': return isEmptyValue(actual) ? null : `attendu vide, ${got}`
    case 'isNotEmpty': return !isEmptyValue(actual) ? null : `attendu non vide, ${got}`
    default: return `opérateur inconnu : ${String(op)}`
  }
}

export function assertName(a: Pick<ApiAssert, 'expr' | 'op' | 'value'>): string {
  return UNARY_ASSERT_OPS.includes(a.op) ? `${a.expr} ${a.op}` : `${a.expr} ${a.op} ${a.value}`.trim()
}

export function runAsserts(asserts: ApiAssert[], res: ScriptResponse, vars: Record<string, string> = {}): TestResult[] {
  return asserts
    .filter((a) => a.enabled && a.expr.trim())
    .map((a) => {
      const name = assertName(a)
      try {
        const actual = evalExpr(a.expr, res, vars)
        const error = checkAssert(a.op, actual, interpolate(a.value, vars))
        return error === null ? { name, passed: true } : { name, passed: false, error }
      } catch (e) {
        return { name, passed: false, error: e instanceof Error ? e.message : String(e) }
      }
    })
}
