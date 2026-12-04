import type { DbDriver } from '@/api/connections'
import type { FilterRow, QueryColumn } from '@/stores/editor.store'
import { RAW_FILTER, isMongo, isRedis, mongoFilterDocument, sqlFilterClause } from '@/lib/query-dialect'

/**
 * Grid filters of a table tab as text, and back: the WHERE clause the tab runs
 * (SQL) or its find filter (MongoDB). Text that cannot be turned back into rows
 * is kept as a single RAW filter when it is one self-contained clause.
 */

export const FILTER_OPERATORS = ['=', '!=', '>', '<', '>=', '<=', 'LIKE', 'NOT LIKE', 'ILIKE', 'IN', 'NOT IN', 'IS NULL', 'IS NOT NULL'] as const

export const filterHasValue = (operator: string): boolean => operator !== 'IS NULL' && operator !== 'IS NOT NULL'

export const isRawFilter = (filters: FilterRow[]): boolean => filters.some((f) => f.operator === RAW_FILTER)

/** Filters as text: the WHERE clause without its keyword, or the find filter ('' = none). */
export function filtersToText(driver: DbDriver | undefined, filters: FilterRow[], columns: QueryColumn[]): string {
  if (isMongo(driver)) {
    const doc = mongoFilterDocument(filters, columns)
    return doc === '{}' ? '' : doc
  }
  return sqlFilterClause(driver, filters)
}

export type ParsedFilterText =
  | { kind: 'rows'; rows: FilterRow[] }
  | { kind: 'raw'; rows: FilterRow[] }
  | { kind: 'error' }

/** Text → filter rows; a self-contained clause that has no row form → one RAW filter. */
export function parseFilterText(driver: DbDriver | undefined, text: string, columns: QueryColumn[]): ParsedFilterText {
  const s = text.trim()
  if (!s) return { kind: 'rows', rows: [] }
  if (isRedis(driver)) return { kind: 'error' }
  if (isMongo(driver)) {
    if (/^\{\s*\}$/.test(s)) return { kind: 'rows', rows: [] }
    const rows = parseMongoRows(s, columns)
    if (rows) return { kind: 'rows', rows }
    return isSafeMongoFilter(s) ? { kind: 'raw', rows: [{ column: '', operator: RAW_FILTER, value: s }] } : { kind: 'error' }
  }
  const rows = parseSqlRows(driver, s, columns)
  if (rows) return { kind: 'rows', rows }
  const clause = s.replace(/^WHERE\s+/i, '').trim()
  return clause && isSafeSqlClause(driver, clause)
    ? { kind: 'raw', rows: [{ column: '', operator: RAW_FILTER, value: clause }] }
    : { kind: 'error' }
}

// ── SQL ──────────────────────────────────────────

type SqlTok =
  | { t: 'ident'; v: string; quoted: boolean }
  | { t: 'str' | 'num' | 'op' | 'kw' | 'punct'; v: string }

const SQL_KEYWORDS = new Set(['AND', 'OR', 'NOT', 'IS', 'NULL', 'LIKE', 'ILIKE', 'IN', 'WHERE'])
const BACKSLASH_ESCAPES: Record<string, string> = { n: '\n', t: '\t', r: '\r', '0': '\0', b: '\b', Z: '\x1a' }

/** Reads a quoted token starting at `i` (the quote); `null` when unterminated. */
function readQuoted(text: string, i: number, close: string, backslash: boolean): { value: string; end: number } | null {
  let out = ''
  let j = i + 1
  while (j < text.length) {
    const c = text[j]!
    if (backslash && c === '\\') {
      const next = text[j + 1]
      if (next === undefined) return null
      out += BACKSLASH_ESCAPES[next] ?? next
      j += 2
      continue
    }
    if (c === close) {
      if (text[j + 1] === close) { out += close; j += 2; continue }
      return { value: out, end: j + 1 }
    }
    out += c
    j++
  }
  return null
}

function tokenizeSql(driver: DbDriver | undefined, text: string): SqlTok[] | null {
  const toks: SqlTok[] = []
  const backslash = driver === 'mysql' || driver === 'snowflake'
  let i = 0
  while (i < text.length) {
    const ch = text[i]!
    const rest = text.slice(i)
    if (/\s/.test(ch)) { i++; continue }
    if ((ch === 'N' || ch === 'n') && text[i + 1] === "'") { i++; continue }
    if (ch === "'" || (ch === '"' && driver === 'mysql')) {
      const q = readQuoted(text, i, ch, backslash)
      if (!q) return null
      toks.push({ t: 'str', v: q.value })
      i = q.end
      continue
    }
    if (ch === '"' || ch === '`' || (ch === '[' && driver === 'mssql')) {
      const q = readQuoted(text, i, ch === '[' ? ']' : ch, false)
      if (!q) return null
      toks.push({ t: 'ident', v: q.value, quoted: true })
      i = q.end
      continue
    }
    const num = /^-?\d+(?:\.\d+)?(?:[eE][+-]?\d+)?/.exec(rest)
    if (num && (ch !== '-' || toks[toks.length - 1]?.t === 'op' || toks[toks.length - 1]?.t === 'punct')) {
      toks.push({ t: 'num', v: num[0] })
      i += num[0].length
      continue
    }
    const op = /^(?:<=|>=|<>|!=|=|<|>)/.exec(rest)
    if (op) { toks.push({ t: 'op', v: op[0] === '<>' ? '!=' : op[0] }); i += op[0].length; continue }
    if (ch === '(' || ch === ')' || ch === ',') { toks.push({ t: 'punct', v: ch }); i++; continue }
    const word = /^[A-Za-z_][A-Za-z0-9_$#]*/.exec(rest)
    if (word) {
      const upper = word[0].toUpperCase()
      toks.push(SQL_KEYWORDS.has(upper) ? { t: 'kw', v: upper } : { t: 'ident', v: word[0], quoted: false })
      i += word[0].length
      continue
    }
    return null
  }
  return toks
}

function resolveColumn(name: string, quoted: boolean, columns: QueryColumn[]): string | null {
  if (columns.length === 0) return name
  if (columns.some((c) => c.name === name)) return name
  if (quoted) return null
  return columns.find((c) => c.name.toLowerCase() === name.toLowerCase())?.name ?? null
}

/** `col op value [AND …]` → rows; `null` for anything else (OR, functions, parentheses…). */
function parseSqlRows(driver: DbDriver | undefined, text: string, columns: QueryColumn[]): FilterRow[] | null {
  const toks = tokenizeSql(driver, text)
  if (!toks) return null
  let p = 0
  const peek = () => toks[p]
  const isKw = (v: string) => { const tok = toks[p]; return tok?.t === 'kw' && tok.v === v }
  const literal = (): string | null => {
    const tok = toks[p]
    if (tok?.t !== 'str' && tok?.t !== 'num') return null
    p++
    return tok.v
  }
  const list = (): string | null => {
    if (peek()?.t !== 'punct' || peek()?.v !== '(') return null
    p++
    const values: string[] = []
    for (;;) {
      const v = literal()
      // A value the comma-separated row form could not give back as is.
      if (v === null || v === '' || v.includes(',') || v !== v.trim()) return null
      values.push(v)
      const tok = toks[p++]
      if (tok?.t === 'punct' && tok.v === ',') continue
      if (tok?.t === 'punct' && tok.v === ')') break
      return null
    }
    return values.join(', ')
  }

  if (isKw('WHERE')) p++
  if (p === toks.length) return null
  const rows: FilterRow[] = []
  for (;;) {
    const colTok = toks[p++]
    if (colTok?.t !== 'ident') return null
    const column = resolveColumn(colTok.v, colTok.quoted, columns)
    if (column === null) return null
    let operator: string
    let value: string | null = ''
    if (isKw('IS')) {
      p++
      const not = isKw('NOT')
      if (not) p++
      if (!isKw('NULL')) return null
      p++
      operator = not ? 'IS NOT NULL' : 'IS NULL'
    } else {
      const not = isKw('NOT')
      if (not) p++
      if (isKw('LIKE') || (!not && isKw('ILIKE'))) {
        operator = `${not ? 'NOT ' : ''}${(toks[p++] as SqlTok).v}`
        value = literal()
      } else if (isKw('IN')) {
        p++
        operator = not ? 'NOT IN' : 'IN'
        value = list()
      } else if (!not && peek()?.t === 'op') {
        operator = toks[p++]!.v
        value = literal()
      } else {
        return null
      }
    }
    if (value === null) return null
    rows.push({ column, operator, value })
    if (p === toks.length) return rows
    if (!isKw('AND')) return null
    p++
  }
}

/**
 * One self-contained condition, safe to put after WHERE: no statement
 * separator, no comment (it would swallow what the server appends), balanced
 * parentheses, closed quotes.
 */
export function isSafeSqlClause(driver: DbDriver | undefined, text: string): boolean {
  const backslash = driver === 'mysql' || driver === 'snowflake'
  let depth = 0
  let i = 0
  while (i < text.length) {
    const ch = text[i]!
    if (ch === "'" || ch === '"' || ch === '`' || (ch === '[' && driver === 'mssql')) {
      const q = readQuoted(text, i, ch === '[' ? ']' : ch, backslash && ch !== '[')
      if (!q) return false
      i = q.end
      continue
    }
    if (ch === ';') return false
    if ((ch === '-' && text[i + 1] === '-') || (ch === '/' && text[i + 1] === '*')) return false
    if (ch === '#' && driver === 'mysql') return false
    if (ch === '(') depth++
    if (ch === ')' && --depth < 0) return false
    i++
  }
  return depth === 0
}

// ── MongoDB ──────────────────────────────────────

type MVal =
  | { k: 'null' }
  | { k: 'str'; v: string }
  | { k: 'num'; v: number }
  | { k: 'bool'; v: boolean }
  | { k: 'call'; name: string; args: MVal[] }
  | { k: 'arr'; items: MVal[] }
  | { k: 'obj'; entries: Array<[string, MVal]> }

const JS_ESCAPES: Record<string, string> = { n: '\n', t: '\t', r: '\r', b: '\b', f: '\f', v: '\v', '0': '\0' }

/** A relaxed reader of the mongosh filter syntax (bare keys, single quotes, ObjectId(…)…). */
function parseMongoValue(text: string): MVal | null {
  let i = 0
  const ws = () => { while (i < text.length && /\s/.test(text[i]!)) i++ }
  const str = (): string | null => {
    const quote = text[i]
    i++
    let out = ''
    while (i < text.length) {
      const c = text[i]!
      if (c === quote) { i++; return out }
      if (c === '\\') {
        const n = text[i + 1]
        if (n === undefined) return null
        if (n === 'u') {
          const hex = text.slice(i + 2, i + 6)
          if (!/^[0-9a-fA-F]{4}$/.test(hex)) return null
          out += String.fromCharCode(parseInt(hex, 16))
          i += 6
          continue
        }
        out += JS_ESCAPES[n] ?? n
        i += 2
        continue
      }
      out += c
      i++
    }
    return null
  }
  const value = (): MVal | null => {
    ws()
    const ch = text[i]
    if (ch === undefined) return null
    if (ch === '"' || ch === "'") {
      const s = str()
      return s === null ? null : { k: 'str', v: s }
    }
    if (ch === '{') {
      i++
      const entries: Array<[string, MVal]> = []
      ws()
      if (text[i] === '}') { i++; return { k: 'obj', entries } }
      for (;;) {
        ws()
        let key: string | null
        if (text[i] === '"' || text[i] === "'") key = str()
        else {
          const m = /^[A-Za-z_$][A-Za-z0-9_$]*/.exec(text.slice(i))
          key = m ? m[0] : null
          if (m) i += m[0].length
        }
        if (key === null) return null
        ws()
        if (text[i] !== ':') return null
        i++
        const v = value()
        if (!v) return null
        entries.push([key, v])
        ws()
        if (text[i] === ',') { i++; ws(); if (text[i] === '}') { i++; return { k: 'obj', entries } } continue }
        if (text[i] === '}') { i++; return { k: 'obj', entries } }
        return null
      }
    }
    if (ch === '[') {
      i++
      const items: MVal[] = []
      ws()
      if (text[i] === ']') { i++; return { k: 'arr', items } }
      for (;;) {
        const v = value()
        if (!v) return null
        items.push(v)
        ws()
        if (text[i] === ',') { i++; continue }
        if (text[i] === ']') { i++; return { k: 'arr', items } }
        return null
      }
    }
    const num = /^-?\d+(?:\.\d+)?(?:[eE][+-]?\d+)?/.exec(text.slice(i))
    if (num) { i += num[0].length; return { k: 'num', v: Number(num[0]) } }
    const word = /^[A-Za-z_$][A-Za-z0-9_$]*/.exec(text.slice(i))
    if (!word) return null
    i += word[0].length
    if (word[0] === 'null') return { k: 'null' }
    if (word[0] === 'true' || word[0] === 'false') return { k: 'bool', v: word[0] === 'true' }
    ws()
    if (text[i] !== '(') return null
    i++
    const args: MVal[] = []
    ws()
    if (text[i] === ')') { i++; return { k: 'call', name: word[0], args } }
    for (;;) {
      const v = value()
      if (!v) return null
      args.push(v)
      ws()
      if (text[i] === ',') { i++; continue }
      if (text[i] === ')') { i++; return { k: 'call', name: word[0], args } }
      return null
    }
  }
  const v = value()
  ws()
  return v && i === text.length ? v : null
}

/** The field conditions of a filter document: its entries, or those of each `$and` item. */
function mongoConditions(doc: MVal): Array<[string, MVal]> | null {
  if (doc.k !== 'obj') return null
  let entries = doc.entries
  if (entries.length === 1 && entries[0]![0] === '$and') {
    const and = entries[0]![1]
    if (and.k !== 'arr') return null
    entries = []
    for (const item of and.items) {
      if (item.k !== 'obj') return null
      entries.push(...item.entries)
    }
  }
  return entries.some(([key]) => key.startsWith('$')) ? null : entries
}

function mongoScalar(v: MVal): string | null {
  if (v.k === 'str') return v.v
  if (v.k === 'num') return String(v.v)
  if (v.k === 'bool') return String(v.v)
  if (v.k === 'call' && v.args.length === 1) return mongoScalar(v.args[0]!)
  return null
}

/** Anchored regular expression (as written for LIKE) → LIKE pattern. */
function regexToLike(re: string): string | null {
  if (!re.startsWith('^') || !re.endsWith('$')) return null
  const body = re.slice(1, -1)
  let out = ''
  for (let i = 0; i < body.length; i++) {
    const c = body[i]!
    if (c === '.') {
      if (body[i + 1] === '*') { out += '%'; i++ } else out += '_'
    } else if (c === '\\') {
      const n = body[++i]
      if (n === undefined || n === '%' || n === '_' || /[A-Za-z0-9]/.test(n)) return null
      out += n
    } else if ('*+?^${}()|[]%_'.includes(c)) {
      return null
    } else {
      out += c
    }
  }
  return out
}

function mongoRow(field: string, v: MVal): FilterRow | null {
  if (v.k === 'null') return { column: field, operator: 'IS NULL', value: '' }
  if (v.k !== 'obj') {
    const value = mongoScalar(v)
    return value === null ? null : { column: field, operator: '=', value }
  }
  const [first, second] = v.entries
  if (!first) return null
  const [op, arg] = first
  if (op === '$regex' && arg.k === 'str') {
    const like = regexToLike(arg.v)
    if (like === null) return null
    if (v.entries.length === 1) return { column: field, operator: 'LIKE', value: like }
    if (v.entries.length === 2 && second![0] === '$options' && second![1].k === 'str' && second![1].v === 'i') {
      return { column: field, operator: 'ILIKE', value: like }
    }
    return null
  }
  if (v.entries.length !== 1) return null
  if (op === '$not') {
    const inner = arg.k === 'obj' && arg.entries.length === 1 ? arg.entries[0]! : null
    const like = inner && inner[0] === '$regex' && inner[1].k === 'str' ? regexToLike(inner[1].v) : null
    return like === null ? null : { column: field, operator: 'NOT LIKE', value: like }
  }
  if (op === '$ne' && arg.k === 'null') return { column: field, operator: 'IS NOT NULL', value: '' }
  if (op === '$in' || op === '$nin') {
    if (arg.k !== 'arr' || arg.items.length === 0) return null
    const values = arg.items.map(mongoScalar)
    if (values.some((x) => x === null || x === '' || x.includes(',') || x !== x.trim())) return null
    return { column: field, operator: op === '$in' ? 'IN' : 'NOT IN', value: values.join(', ') }
  }
  const cmp: Record<string, string> = { $ne: '!=', $gt: '>', $lt: '<', $gte: '>=', $lte: '<=' }
  const value = mongoScalar(arg)
  return cmp[op] && value !== null ? { column: field, operator: cmp[op], value } : null
}

/**
 * Find filter → rows. The rows are kept only when writing them back gives the
 * same filter (types included: `5` on a string field is not `"5"`).
 */
function parseMongoRows(text: string, columns: QueryColumn[]): FilterRow[] | null {
  const doc = parseMongoValue(text)
  const conditions = doc && mongoConditions(doc)
  if (!conditions || conditions.length === 0) return null
  const rows: FilterRow[] = []
  for (const [field, v] of conditions) {
    if (columns.length > 0 && !columns.some((c) => c.name === field)) return null
    const row = mongoRow(field, v)
    if (!row) return null
    rows.push(row)
  }
  const back = parseMongoValue(mongoFilterDocument(rows, columns))
  const backConditions = back && mongoConditions(back)
  return backConditions && JSON.stringify(backConditions) === JSON.stringify(conditions) ? rows : null
}

/** One filter document, nothing chained after it (`{ … }).drop(` is refused). */
export function isSafeMongoFilter(text: string): boolean {
  const s = text.trim()
  if (!s.startsWith('{') || !s.endsWith('}')) return false
  let depth = 0
  let i = 0
  while (i < s.length) {
    const ch = s[i]!
    if (ch === '"' || ch === "'" || ch === '`') {
      let j = i + 1
      while (j < s.length && s[j] !== ch) j += s[j] === '\\' ? 2 : 1
      if (j >= s.length) return false
      i = j + 1
      continue
    }
    if (ch === ';') return false
    if ('{[('.includes(ch)) depth++
    if ('}])'.includes(ch)) {
      depth--
      if (depth < 0 || (depth === 0 && i !== s.length - 1)) return false
    }
    i++
  }
  return depth === 0
}

// ── History ──────────────────────────────────────

export type FilterHistoryEntry = { text: string; filters: FilterRow[]; at: number }

export const FILTER_HISTORY_CAP = 50

export const filterHistoryKey = (connectionId: string, database: string | null | undefined, table: string): string =>
  JSON.stringify([connectionId, database ?? null, table])

const normalizeText = (text: string) => text.replace(/\s+/g, ' ').trim()

/** Most recent first; the same filter (whitespace aside) only once. */
export function pushFilterHistory(list: FilterHistoryEntry[], entry: FilterHistoryEntry, cap = FILTER_HISTORY_CAP): FilterHistoryEntry[] {
  const key = normalizeText(entry.text)
  if (!key) return list
  return [entry, ...list.filter((e) => normalizeText(e.text) !== key)].slice(0, cap)
}

export function searchFilterHistory(list: FilterHistoryEntry[], query: string): FilterHistoryEntry[] {
  const needle = normalizeText(query).toLowerCase()
  return needle ? list.filter((e) => normalizeText(e.text).toLowerCase().includes(needle)) : list
}

/** "il y a 5 minutes" / "5 minutes ago". */
export function relativeTime(at: number, now: number, locale: string): string {
  const rtf = new Intl.RelativeTimeFormat(locale, { numeric: 'auto' })
  const seconds = Math.round((at - now) / 1000)
  const units: Array<[Intl.RelativeTimeFormatUnit, number]> = [['year', 31536000], ['month', 2592000], ['week', 604800], ['day', 86400], ['hour', 3600], ['minute', 60]]
  for (const [unit, size] of units) {
    if (Math.abs(seconds) >= size) return rtf.format(Math.trunc(seconds / size), unit)
  }
  return rtf.format(0, 'second')
}
