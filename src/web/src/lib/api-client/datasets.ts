// Datasets ("jeux de données") of an API collection: one runner iteration per row, each column a `{{variable}}`.
// Pure helpers: parsing of CSV / JSON / pasted blocks, grid edits and CSV export.

export type DatasetSummary = { id: string; name: string; columns: string[]; rowCount: number; updatedAt: string }
export type Dataset = { id: string; name: string; columns: string[]; rows: string[][]; updatedAt: string }
export type DatasetInput = { name: string; columns: string[]; rows: string[][] }
export type DatasetTable = { columns: string[]; rows: string[][] }

export const DATASET_MAX_COLUMNS = 200
export const DATASET_MAX_ROWS = 10_000

const DELIMITERS = [';', ',', '\t'] as const

/** Counts the delimiters of the first line (outside quotes) and picks the most frequent one; `,` by default. */
export function detectDelimiter(text: string): string {
  const counts = new Map<string, number>(DELIMITERS.map((d) => [d, 0]))
  let inQuotes = false
  for (let i = 0; i < text.length; i++) {
    const ch = text[i]!
    if (ch === '"') inQuotes = !inQuotes
    else if (!inQuotes && (ch === '\n' || ch === '\r')) break
    else if (!inQuotes && counts.has(ch)) counts.set(ch, counts.get(ch)! + 1)
  }
  let best = ','
  let max = 0
  for (const [d, n] of counts) if (n > max) { best = d; max = n }
  return best
}

/** RFC 4180 parsing: quoted fields may hold the delimiter, `""` and line breaks. Blank lines are dropped. */
export function parseDelimited(text: string, delimiter = detectDelimiter(text)): string[][] {
  const src = text.charCodeAt(0) === 0xfeff ? text.slice(1) : text
  const rows: string[][] = []
  let row: string[] = []
  let field = ''
  let inQuotes = false
  let quoted = false
  const endRow = () => {
    row.push(field)
    if (row.length > 1 || row[0] !== '' || quoted) rows.push(row)
    row = []
    field = ''
    quoted = false
  }
  for (let i = 0; i < src.length; i++) {
    const ch = src[i]!
    if (inQuotes) {
      if (ch === '"') {
        if (src[i + 1] === '"') { field += '"'; i++ } else inQuotes = false
      } else field += ch
    } else if (ch === '"' && field === '') {
      inQuotes = true
      quoted = true
    } else if (ch === delimiter) {
      row.push(field)
      field = ''
    } else if (ch === '\n' || ch === '\r') {
      if (ch === '\r' && src[i + 1] === '\n') i++
      endRow()
    } else field += ch
  }
  if (field !== '' || row.length > 0 || quoted) endRow()
  return rows
}

/** Trimmed, non-empty and distinct column names (`col1`, `name_2`…). */
export function uniqueColumnNames(names: string[]): string[] {
  const used = new Set<string>()
  return names.map((raw, i) => {
    const base = raw.trim() || `col${i + 1}`
    let name = base
    for (let n = 2; used.has(name); n++) name = `${base}_${n}`
    used.add(name)
    return name
  })
}

/** Every row padded (or cut) to the number of columns. */
export function normalizeRows(columnCount: number, rows: string[][]): string[][] {
  return rows.map((r) => (r.length === columnCount ? r : Array.from({ length: columnCount }, (_, i) => r[i] ?? '')))
}

function fromMatrix(matrix: string[][]): DatasetTable {
  if (!matrix.length) return { columns: [], rows: [] }
  const width = Math.max(...matrix.map((r) => r.length))
  const header = Array.from({ length: width }, (_, i) => matrix[0]![i] ?? '')
  const columns = uniqueColumnNames(header)
  return { columns, rows: normalizeRows(columns.length, matrix.slice(1)) }
}

/** A CSV file: the first line holds the column names, the delimiter (`;` `,` or tab) is detected. */
export function parseCsvDataset(text: string, delimiter?: string): DatasetTable {
  return fromMatrix(parseDelimited(text, delimiter ?? detectDelimiter(text)))
}

function cellText(v: unknown): string {
  if (v === undefined || v === null) return ''
  if (typeof v === 'string') return v
  if (typeof v === 'number' || typeof v === 'boolean' || typeof v === 'bigint') return String(v)
  return JSON.stringify(v)
}

/** A JSON array of objects (or an object holding one): the columns are the union of the keys, in order. */
export function parseJsonDataset(text: string): DatasetTable {
  const data: unknown = JSON.parse(text.charCodeAt(0) === 0xfeff ? text.slice(1) : text)
  let items: unknown[] | null = Array.isArray(data) ? data : null
  if (!items && data && typeof data === 'object') {
    items = Object.values(data as Record<string, unknown>).find((v): v is unknown[] => Array.isArray(v)) ?? null
  }
  if (!items) throw new Error('JSON : un tableau d’objets est attendu.')
  if (items.every((x) => Array.isArray(x))) return fromMatrix((items as unknown[][]).map((r) => r.map(cellText)))
  const columns: string[] = []
  const seen = new Set<string>()
  for (const item of items) {
    if (!item || typeof item !== 'object' || Array.isArray(item)) continue
    for (const k of Object.keys(item)) if (!seen.has(k)) { seen.add(k); columns.push(k) }
  }
  const rows = items.map((item) => {
    const obj = item && typeof item === 'object' && !Array.isArray(item) ? (item as Record<string, unknown>) : {}
    return columns.map((c) => cellText(obj[c]))
  })
  return { columns: uniqueColumnNames(columns), rows }
}

/** A block copied from a spreadsheet (tab separated) or a CSV snippet, without header. */
export function parseClipboard(text: string): string[][] {
  const trimmed = text.replace(/(\r?\n)+$/, '')
  if (!trimmed) return []
  const delimiter = trimmed.includes('\t') ? '\t' : detectDelimiter(trimmed)
  const hasSep = trimmed.includes(delimiter)
  if (!hasSep && !trimmed.includes('"')) return trimmed.split(/\r?\n/).map((l) => [l])
  return parseDelimited(trimmed, delimiter)
}

/**
 * Pastes a block at a cell, growing the table (new rows, new columns named `colN`) as needed.
 * On an empty table, the first line of the block names the columns.
 */
export function pasteBlock(table: DatasetTable, at: { row: number; col: number }, block: string[][]): DatasetTable {
  if (!block.length) return table
  if (!table.columns.length) return fromMatrix(block.length > 1 ? block : [block[0]!.map(() => ''), block[0]!])
  const width = Math.max(...block.map((r) => r.length))
  const columns = [...table.columns]
  const need = at.col + width
  if (need > columns.length) {
    const added = uniqueColumnNames([...columns, ...Array.from({ length: need - columns.length }, () => '')])
    columns.splice(0, columns.length, ...added)
  }
  const rows = normalizeRows(columns.length, table.rows).map((r) => [...r])
  while (rows.length < at.row + block.length) rows.push(columns.map(() => ''))
  block.forEach((line, i) => {
    line.forEach((value, j) => { rows[at.row + i]![at.col + j] = value })
  })
  return { columns, rows }
}

/** Replaces the table, or appends the rows of `incoming` (its new columns are added at the end). */
export function mergeTables(base: DatasetTable, incoming: DatasetTable, mode: 'replace' | 'append'): DatasetTable {
  if (mode === 'replace' || !base.columns.length) return { columns: [...incoming.columns], rows: normalizeRows(incoming.columns.length, incoming.rows) }
  const columns = [...base.columns]
  for (const c of incoming.columns) if (!columns.includes(c)) columns.push(c)
  const index = incoming.columns.map((c) => columns.indexOf(c))
  const rows = normalizeRows(columns.length, base.rows)
  for (const r of incoming.rows) {
    const out = columns.map(() => '')
    index.forEach((target, i) => { out[target] = r[i] ?? '' })
    rows.push(out)
  }
  return { columns, rows }
}

function csvField(v: string, delimiter: string): string {
  return v.includes('"') || v.includes(delimiter) || v.includes('\n') || v.includes('\r') ? `"${v.replace(/"/g, '""')}"` : v
}

export function toCsv(table: DatasetTable, delimiter = ','): string {
  const line = (r: string[]) => r.map((v) => csvField(v, delimiter)).join(delimiter)
  return [table.columns, ...normalizeRows(table.columns.length, table.rows)].map(line).join('\r\n') + '\r\n'
}

/** The variables of one iteration: `{ column: value }`. */
export function rowData(columns: string[], row: string[]): Record<string, string> {
  const out: Record<string, string> = {}
  columns.forEach((c, i) => { out[c] = row[i] ?? '' })
  return out
}

/** `email=a@b.c, role=admin` cut to `max` characters, for the runner's iteration headers. */
export function rowSummary(data: Record<string, string>, max = 80): string {
  const s = Object.entries(data).map(([k, v]) => `${k}=${v}`).join(', ')
  return s.length > max ? `${s.slice(0, max - 1)}…` : s
}

/** Moves an item of an array (columns reordering). */
export function moveItem<T>(list: T[], from: number, to: number): T[] {
  if (from === to || from < 0 || to < 0 || from >= list.length || to >= list.length) return list
  const out = [...list]
  const [x] = out.splice(from, 1)
  out.splice(to, 0, x!)
  return out
}

/** Moves a column (its name and the values of every row). */
export function moveColumn(table: DatasetTable, from: number, to: number): DatasetTable {
  return { columns: moveItem(table.columns, from, to), rows: table.rows.map((r) => moveItem(normalizeRows(table.columns.length, [r])[0]!, from, to)) }
}

/** The table's problems against the server limits, or null. */
export function datasetLimitError(table: DatasetTable): string | null {
  if (table.columns.length > DATASET_MAX_COLUMNS) return `${DATASET_MAX_COLUMNS} colonnes au plus.`
  if (table.rows.length > DATASET_MAX_ROWS) return `${DATASET_MAX_ROWS} lignes au plus.`
  return null
}

export type DatasetFileKind = 'csv' | 'json' | 'xlsx'

export function datasetFileKind(name: string): DatasetFileKind | null {
  const ext = name.split('.').pop()?.toLowerCase()
  if (ext === 'csv' || ext === 'tsv' || ext === 'txt') return 'csv'
  if (ext === 'json') return 'json'
  if (ext === 'xlsx' || ext === 'xls') return 'xlsx'
  return null
}

/** Parses a text file: JSON when it looks like JSON, CSV otherwise. */
export function parseDatasetText(text: string, kind: DatasetFileKind | null): DatasetTable {
  const looksJson = /^\s*[[{]/.test(text.charCodeAt(0) === 0xfeff ? text.slice(1) : text)
  if (kind === 'json' || (kind === null && looksJson)) return parseJsonDataset(text)
  return parseCsvDataset(text)
}

/** Reads a dropped / chosen file: CSV, TSV, JSON or Excel (first sheet). */
export async function readDatasetFile(file: File): Promise<DatasetTable> {
  const kind = datasetFileKind(file.name)
  if (kind === 'xlsx') {
    const XLSX = await import('xlsx')
    const wb = XLSX.read(await file.arrayBuffer(), { type: 'array' })
    const sheet = wb.SheetNames[0] ? wb.Sheets[wb.SheetNames[0]] : undefined
    if (!sheet) return { columns: [], rows: [] }
    const matrix = XLSX.utils.sheet_to_json<unknown[]>(sheet, { header: 1, defval: '', raw: false, blankrows: false })
    return fromMatrix(matrix.map((r) => r.map(cellText)))
  }
  return parseDatasetText(await file.text(), kind)
}
