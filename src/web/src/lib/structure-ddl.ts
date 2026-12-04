import type { TableStructure } from '@/api/connections'
import { splitSqlStatements } from '@/lib/sql-split'
import { splitMssqlStatements } from '@/lib/mssql-split'

/**
 * DDL of the table structure editor: the edited table (columns, primary key,
 * indexes, foreign keys, triggers) diffed against what was loaded, turned into
 * the statements of one dialect. Identifiers are always quoted. What a dialect
 * cannot do in place (SQLite column changes, SQL Server identity changes…)
 * becomes a warning instead of a statement.
 */

export type StructureDialect = 'postgresql' | 'mysql' | 'mssql' | 'oracle' | 'sqlite'

export const STRUCTURE_DIALECTS: readonly StructureDialect[] = ['postgresql', 'mysql', 'mssql', 'oracle', 'sqlite']

export type ColumnSpec = {
  name: string
  dataType: string
  nullable: boolean
  /** SQL expression, `''` for none. */
  defaultValue: string
  identity: boolean
  comment: string
}

export type ColumnDraft = ColumnSpec & {
  /** `null` for a new column. */
  originalName: string | null
  primaryKey: boolean
  deleted: boolean
  original?: ColumnSpec & { primaryKey: boolean; defaultConstraint?: string | null }
}

export type IndexSpec = {
  name: string
  columns: string[]
  unique: boolean
  /** Access method / index kind; `''` for the default. */
  method: string
  /** Partial index predicate (PostgreSQL, SQL Server, SQLite). */
  where: string
  /** SQL Server / PostgreSQL `INCLUDE` columns. */
  include: string[]
}

export type IndexDraft = IndexSpec & {
  originalName: string | null
  deleted: boolean
  /** PostgreSQL: `CREATE INDEX CONCURRENTLY` / `DROP INDEX CONCURRENTLY`. */
  concurrently?: boolean
  /** Backs a constraint (unique constraint): dropped with `DROP CONSTRAINT`. */
  constraint?: boolean
  /** Has expression parts: can be dropped, not rebuilt. */
  expression?: boolean
  original?: IndexSpec
}

export type ForeignKeySpec = {
  name: string
  columns: string[]
  /** `''` for the table's own schema. */
  referencedSchema: string
  referencedTable: string
  referencedColumns: string[]
  onDelete: string
  onUpdate: string
}

export type ForeignKeyDraft = ForeignKeySpec & {
  originalName: string | null
  deleted: boolean
  original?: ForeignKeySpec
}

export type TriggerDraft = {
  /** `null` for a new trigger. */
  originalName: string | null
  name: string
  /** Full SQL creating the trigger (and its function for PostgreSQL). */
  sql: string
  originalSql: string
  enabled: boolean
  originalEnabled: boolean
  deleted: boolean
}

export type TableOptions = {
  tablespace?: string
  fillFactor?: string
  engine?: string
  charset?: string
  collation?: string
  autoIncrement?: string
}

export type TableDraft = {
  /** `null` for a new table. */
  originalName: string | null
  name: string
  schema: string | null
  comment: string
  originalComment: string
  /** Name of the existing primary key constraint. */
  primaryKeyName: string | null
  columns: ColumnDraft[]
  indexes: IndexDraft[]
  foreignKeys: ForeignKeyDraft[]
  triggers: TriggerDraft[]
  options?: TableOptions
  /** Existing column names in their original order (MySQL reordering). */
  originalOrder?: string[]
}

export type StructureDdl = { statements: string[]; warnings: string[] }

// ── Quoting ─────────────────────────────────────

export function qi(d: StructureDialect, name: string): string {
  if (d === 'mysql') return '`' + name.replace(/`/g, '``') + '`'
  if (d === 'mssql') return '[' + name.replace(/]/g, ']]') + ']'
  return '"' + name.replace(/"/g, '""') + '"'
}

export function str(d: StructureDialect, value: string): string {
  const escaped = d === 'mysql' ? value.replace(/\\/g, '\\\\') : value
  return `${d === 'mssql' ? 'N' : ''}'${escaped.replace(/'/g, "''")}'`
}

/** Schema-qualified name; MySQL and SQLite stay on the connection's database. */
export function qname(d: StructureDialect, schema: string | null | undefined, name: string): string {
  return schema && d !== 'mysql' && d !== 'sqlite' ? `${qi(d, schema)}.${qi(d, name)}` : qi(d, name)
}

const list = (d: StructureDialect, names: string[]) => names.map((n) => qi(d, n)).join(', ')

/** `NO_ACTION` → `NO ACTION`; empty → `NO ACTION`. */
export function normalizeAction(action: string | null | undefined): string {
  const a = (action ?? '').replace(/_/g, ' ').trim().toUpperCase()
  return a || 'NO ACTION'
}

export const FK_ACTIONS: Record<StructureDialect, string[]> = {
  postgresql: ['NO ACTION', 'RESTRICT', 'CASCADE', 'SET NULL', 'SET DEFAULT'],
  mysql: ['NO ACTION', 'RESTRICT', 'CASCADE', 'SET NULL'],
  mssql: ['NO ACTION', 'CASCADE', 'SET NULL', 'SET DEFAULT'],
  oracle: ['NO ACTION', 'CASCADE', 'SET NULL'],
  sqlite: ['NO ACTION', 'RESTRICT', 'CASCADE', 'SET NULL', 'SET DEFAULT'],
}

/** Index kinds offered per dialect; the first is the default. */
export const INDEX_METHODS: Record<StructureDialect, string[]> = {
  postgresql: ['btree', 'hash', 'gin', 'gist', 'spgist', 'brin'],
  mysql: ['BTREE', 'HASH', 'FULLTEXT', 'SPATIAL'],
  mssql: ['NONCLUSTERED', 'CLUSTERED'],
  oracle: ['NORMAL', 'BITMAP'],
  sqlite: [],
}

export const TRIGGER_TOGGLE: Record<StructureDialect, boolean> = {
  postgresql: true, mysql: false, mssql: true, oracle: true, sqlite: false,
}

// ── Pieces ──────────────────────────────────────

function identityClause(d: StructureDialect): string {
  if (d === 'mysql') return 'AUTO_INCREMENT'
  if (d === 'mssql') return 'IDENTITY(1,1)'
  return 'GENERATED BY DEFAULT AS IDENTITY'
}

/** Column definition for CREATE TABLE / ADD COLUMN (no constraint name for SQL Server defaults). */
function columnDef(d: StructureDialect, c: ColumnSpec, table: string, opts: { inlinePk?: boolean } = {}): string {
  const parts = [qi(d, c.name), c.dataType.trim()]
  if (d === 'sqlite') {
    if (opts.inlinePk) parts.push('PRIMARY KEY' + (c.identity ? ' AUTOINCREMENT' : ''))
    if (!c.nullable) parts.push('NOT NULL')
    if (c.defaultValue) parts.push(`DEFAULT ${c.defaultValue}`)
    return parts.join(' ')
  }
  if (d === 'mysql') {
    parts.push(c.nullable ? 'NULL' : 'NOT NULL')
    if (c.defaultValue) parts.push(`DEFAULT ${c.defaultValue}`)
    if (c.identity) parts.push('AUTO_INCREMENT')
    if (c.comment) parts.push(`COMMENT ${str(d, c.comment)}`)
    return parts.join(' ')
  }
  if (d === 'mssql') {
    if (c.identity) parts.push(identityClause(d))
    parts.push(c.nullable ? 'NULL' : 'NOT NULL')
    if (c.defaultValue) parts.push(`CONSTRAINT ${qi(d, defaultConstraintName(table, c.name))} DEFAULT ${c.defaultValue}`)
    return parts.join(' ')
  }
  // PostgreSQL, Oracle: DEFAULT before the constraints; identity excludes a default.
  if (c.identity) parts.push(identityClause(d))
  else if (c.defaultValue) parts.push(`DEFAULT ${c.defaultValue}`)
  if (!c.nullable) parts.push('NOT NULL')
  return parts.join(' ')
}

export function defaultConstraintName(table: string, column: string): string {
  return `DF_${table}_${column}`
}

function fkReference(d: StructureDialect, fk: ForeignKeySpec, schema: string | null): string {
  const refSchema = fk.referencedSchema || (d === 'mysql' ? '' : schema ?? '')
  const ref = d === 'mysql' && refSchema ? `${qi(d, refSchema)}.${qi(d, fk.referencedTable)}` : qname(d, refSchema || null, fk.referencedTable)
  let sql = `FOREIGN KEY (${list(d, fk.columns)}) REFERENCES ${ref} (${list(d, fk.referencedColumns)})`
  const del = normalizeAction(fk.onDelete)
  const upd = normalizeAction(fk.onUpdate)
  if (del !== 'NO ACTION') sql += ` ON DELETE ${del}`
  if (upd !== 'NO ACTION' && d !== 'oracle') sql += ` ON UPDATE ${upd}`
  return sql
}

function fkWarnings(d: StructureDialect, fk: ForeignKeySpec, warnings: string[]) {
  if (d !== 'oracle' && d !== 'mssql') return
  const allowed = FK_ACTIONS[d]
  const del = normalizeAction(fk.onDelete)
  if (!allowed.includes(del)) warnings.push(`${fk.name}: ON DELETE ${del} is not supported, ignored.`)
  const upd = normalizeAction(fk.onUpdate)
  if (d === 'oracle' && upd !== 'NO ACTION') warnings.push(`${fk.name}: Oracle has no ON UPDATE action, ignored.`)
  else if (!allowed.includes(upd)) warnings.push(`${fk.name}: ON UPDATE ${upd} is not supported, ignored.`)
}

function fkClause(d: StructureDialect, fk: ForeignKeySpec, schema: string | null): string {
  const clean = { ...fk }
  if (d === 'oracle' || d === 'mssql') {
    if (!FK_ACTIONS[d].includes(normalizeAction(fk.onDelete))) clean.onDelete = 'NO ACTION'
    if (d === 'oracle' || !FK_ACTIONS[d].includes(normalizeAction(fk.onUpdate))) clean.onUpdate = 'NO ACTION'
  }
  return `CONSTRAINT ${qi(d, fk.name)} ${fkReference(d, clean, schema)}`
}

function createIndex(d: StructureDialect, idx: IndexDraft, table: string, schema: string | null): string {
  const method = idx.method.trim()
  const cols = list(d, idx.columns)
  const where = idx.where.trim()
  const include = idx.include.filter(Boolean)
  switch (d) {
    case 'postgresql': {
      let sql = `CREATE ${idx.unique ? 'UNIQUE ' : ''}INDEX ${idx.concurrently ? 'CONCURRENTLY ' : ''}${qi(d, idx.name)} ON ${qname(d, schema, table)}`
      if (method && method.toLowerCase() !== 'btree') sql += ` USING ${method.toLowerCase()}`
      sql += ` (${cols})`
      if (include.length) sql += ` INCLUDE (${list(d, include)})`
      if (where) sql += ` WHERE ${where}`
      return sql
    }
    case 'mysql': {
      const m = method.toUpperCase()
      const kind = m === 'FULLTEXT' || m === 'SPATIAL' ? `${m} ` : idx.unique ? 'UNIQUE ' : ''
      let sql = `CREATE ${kind}INDEX ${qi(d, idx.name)} ON ${qi(d, table)} (${cols})`
      if (m === 'HASH') sql += ' USING HASH'
      return sql
    }
    case 'mssql': {
      const m = method.toUpperCase()
      const kind = m === 'CLUSTERED' ? 'CLUSTERED ' : 'NONCLUSTERED '
      let sql = `CREATE ${idx.unique ? 'UNIQUE ' : ''}${kind}INDEX ${qi(d, idx.name)} ON ${qname(d, schema, table)} (${cols})`
      if (include.length) sql += ` INCLUDE (${list(d, include)})`
      if (where) sql += ` WHERE ${where}`
      return sql
    }
    case 'oracle': {
      const bitmap = method.toUpperCase() === 'BITMAP'
      const kind = bitmap ? 'BITMAP ' : idx.unique ? 'UNIQUE ' : ''
      return `CREATE ${kind}INDEX ${qname(d, schema, idx.name)} ON ${qname(d, schema, table)} (${cols})`
    }
    case 'sqlite': {
      let sql = `CREATE ${idx.unique ? 'UNIQUE ' : ''}INDEX ${qi(d, idx.name)} ON ${qi(d, table)} (${cols})`
      if (where) sql += ` WHERE ${where}`
      return sql
    }
  }
}

function dropIndex(d: StructureDialect, idx: IndexDraft, name: string, table: string, schema: string | null, warnings: string[]): string | null {
  if (idx.constraint && d !== 'mysql') {
    if (d === 'sqlite') {
      warnings.push(`SQLite cannot drop the index ${name} of a UNIQUE constraint without rebuilding the table.`)
      return null
    }
    return `ALTER TABLE ${qname(d, schema, table)} DROP CONSTRAINT ${qi(d, name)}`
  }
  switch (d) {
    case 'postgresql': return `DROP INDEX ${idx.concurrently ? 'CONCURRENTLY ' : ''}${qname(d, schema, name)}`
    case 'mysql': return `DROP INDEX ${qi(d, name)} ON ${qi(d, table)}`
    case 'mssql': return `DROP INDEX ${qi(d, name)} ON ${qname(d, schema, table)}`
    case 'oracle': return `DROP INDEX ${qname(d, schema, name)}`
    case 'sqlite': return `DROP INDEX ${qi(d, name)}`
  }
}

function dropTrigger(d: StructureDialect, name: string, table: string, schema: string | null): string {
  if (d === 'postgresql') return `DROP TRIGGER ${qi(d, name)} ON ${qname(d, schema, table)}`
  return `DROP TRIGGER ${qname(d, schema, name)}`
}

export function toggleTrigger(d: StructureDialect, name: string, enabled: boolean, table: string, schema: string | null): string | null {
  const verb = enabled ? 'ENABLE' : 'DISABLE'
  if (d === 'postgresql') return `ALTER TABLE ${qname(d, schema, table)} ${verb} TRIGGER ${qi(d, name)}`
  if (d === 'mssql') return `${verb} TRIGGER ${qname(d, schema, name)} ON ${qname(d, schema, table)}`
  if (d === 'oracle') return `ALTER TRIGGER ${qname(d, schema, name)} ${verb}`
  return null
}

/** The statements of a trigger's SQL as the user wrote it. */
export function triggerStatements(d: StructureDialect, sql: string): string[] {
  const text = sql.trim()
  if (!text) return []
  // The PostgreSQL template holds the function then the trigger ($$ bodies are kept whole).
  if (d === 'postgresql') return splitSqlStatements(text)
  if (d === 'mssql') return splitMssqlStatements(text).map((s) => s.replace(/;\s*$/, ''))
  // PL/SQL ends with `END;`, which belongs to the block.
  if (d === 'oracle') return [text]
  return [text.replace(/;\s*$/, '')]
}

function mssqlDescription(op: 'add' | 'update' | 'drop', value: string, schema: string | null, table: string, column?: string): string {
  const d: StructureDialect = 'mssql'
  const proc = op === 'add' ? 'sp_addextendedproperty' : op === 'update' ? 'sp_updateextendedproperty' : 'sp_dropextendedproperty'
  const args = [`@name = N'MS_Description'`]
  if (op !== 'drop') args.push(`@value = ${str(d, value)}`)
  args.push(`@level0type = N'SCHEMA'`, `@level0name = ${str(d, schema || 'dbo')}`, `@level1type = N'TABLE'`, `@level1name = ${str(d, table)}`)
  if (column !== undefined) args.push(`@level2type = N'COLUMN'`, `@level2name = ${str(d, column)}`)
  return `EXEC sys.${proc} ${args.join(', ')}`
}

function commentStatement(d: StructureDialect, before: string, after: string, schema: string | null, table: string, column?: string): string | null {
  if (before === after) return null
  const target = column === undefined ? `TABLE ${qname(d, schema, table)}` : `COLUMN ${qname(d, schema, table)}.${qi(d, column)}`
  switch (d) {
    case 'postgresql': return `COMMENT ON ${target} IS ${after ? str(d, after) : 'NULL'}`
    case 'oracle': return `COMMENT ON ${target} IS ${str(d, after)}`
    case 'mysql': return column === undefined ? `ALTER TABLE ${qi(d, table)} COMMENT = ${str(d, after)}` : null
    case 'mssql': return mssqlDescription(!before ? 'add' : !after ? 'drop' : 'update', after, schema, table, column)
    case 'sqlite': return null
  }
}

function sameList(a: string[], b: string[]): boolean {
  return a.length === b.length && a.every((x, i) => x === b[i])
}

export function indexChanged(idx: IndexDraft): boolean {
  const o = idx.original
  if (!o) return true
  return idx.name !== o.name || !sameList(idx.columns, o.columns) || idx.unique !== o.unique
    || idx.method.toLowerCase() !== o.method.toLowerCase() || idx.where.trim() !== o.where.trim() || !sameList(idx.include, o.include)
}

export function foreignKeyChanged(fk: ForeignKeyDraft): boolean {
  const o = fk.original
  if (!o) return true
  return fk.name !== o.name || !sameList(fk.columns, o.columns) || fk.referencedSchema !== o.referencedSchema
    || fk.referencedTable !== o.referencedTable || !sameList(fk.referencedColumns, o.referencedColumns)
    || normalizeAction(fk.onDelete) !== normalizeAction(o.onDelete) || normalizeAction(fk.onUpdate) !== normalizeAction(o.onUpdate)
}

export function columnChanged(c: ColumnDraft): boolean {
  const o = c.original
  if (!o || c.originalName === null) return true
  return c.name !== o.name || columnSpecChanged(c)
}

function columnSpecChanged(c: ColumnDraft): boolean {
  const o = c.original!
  return c.dataType.trim() !== o.dataType.trim() || c.nullable !== o.nullable || c.defaultValue.trim() !== o.defaultValue.trim()
    || c.identity !== o.identity || c.comment !== o.comment
}

const indexReady = (i: IndexDraft) => !!i.name.trim() && i.columns.length > 0
const fkReady = (f: ForeignKeyDraft) => !!f.name.trim() && f.columns.length > 0 && !!f.referencedTable.trim() && f.referencedColumns.length === f.columns.length

// ── Templates ───────────────────────────────────

export function triggerTemplate(d: StructureDialect, table: string, schema: string | null, name: string): string {
  const t = qname(d, schema, table)
  switch (d) {
    case 'postgresql': {
      const fn = qname(d, schema, `${name}_fn`)
      return `CREATE OR REPLACE FUNCTION ${fn}() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
  -- NEW / OLD hold the row being written
  RETURN NEW;
END;
$$;

CREATE TRIGGER ${qi(d, name)}
BEFORE INSERT OR UPDATE ON ${t}
FOR EACH ROW EXECUTE FUNCTION ${fn}();`
    }
    case 'mysql':
      return `CREATE TRIGGER ${qi(d, name)}
BEFORE INSERT ON ${t}
FOR EACH ROW
BEGIN
  -- SET NEW.column = ...;
END`
    case 'mssql':
      return `CREATE TRIGGER ${qname(d, schema, name)}
ON ${t}
AFTER INSERT, UPDATE
AS
BEGIN
  SET NOCOUNT ON;
  -- the inserted / deleted tables hold the rows
END`
    case 'oracle':
      return `CREATE OR REPLACE TRIGGER ${qname(d, schema, name)}
BEFORE INSERT OR UPDATE ON ${t}
FOR EACH ROW
BEGIN
  NULL; -- :NEW / :OLD hold the row
END;`
    case 'sqlite':
      return `CREATE TRIGGER ${qi(d, name)}
AFTER INSERT ON ${t}
FOR EACH ROW
BEGIN
  SELECT 1; -- NEW / OLD hold the row
END`
  }
}

// ── Diff ────────────────────────────────────────

export function generateStructureDdl(d: StructureDialect, draft: TableDraft): StructureDdl {
  return draft.originalName ? alterTable(d, draft) : createTable(d, draft)
}

function createTable(d: StructureDialect, t: TableDraft): StructureDdl {
  const statements: string[] = []
  const warnings: string[] = []
  const name = t.name.trim()
  const cols = t.columns.filter((c) => !c.deleted && c.name.trim())
  if (!name || cols.length === 0) return { statements, warnings }
  const schema = t.schema
  const pk = cols.filter((c) => c.primaryKey)
  const sqliteInlinePk = d === 'sqlite' && pk.length === 1
  const defs = cols.map((c) => '  ' + columnDef(d, c, name, { inlinePk: sqliteInlinePk && c.primaryKey }))
  if (d === 'sqlite') {
    for (const c of cols) if (c.identity && !(sqliteInlinePk && c.primaryKey && /^integer$/i.test(c.dataType.trim()))) {
      warnings.push(`SQLite: ${c.name} can only auto-increment as the single INTEGER PRIMARY KEY.`)
    }
  }
  if (pk.length > 0 && !sqliteInlinePk) {
    const constraint = d === 'mssql' ? `CONSTRAINT ${qi(d, `PK_${name}`)} ` : ''
    defs.push(`  ${constraint}PRIMARY KEY (${list(d, pk.map((c) => c.name))})`)
  }
  for (const fk of t.foreignKeys) {
    if (fk.deleted || !fkReady(fk)) continue
    fkWarnings(d, fk, warnings)
    defs.push(`  ${fkClause(d, fk, schema)}`)
  }
  let sql = `CREATE TABLE ${qname(d, schema, name)} (\n${defs.join(',\n')}\n)`
  const o = t.options ?? {}
  if (d === 'postgresql') {
    if (o.fillFactor?.trim()) sql += ` WITH (fillfactor = ${Number(o.fillFactor)})`
    if (o.tablespace?.trim()) sql += ` TABLESPACE ${qi(d, o.tablespace.trim())}`
  }
  if (d === 'mysql') {
    if (o.engine?.trim()) sql += ` ENGINE = ${o.engine.trim()}`
    if (o.charset?.trim()) sql += ` DEFAULT CHARSET = ${o.charset.trim()}`
    if (o.collation?.trim()) sql += ` COLLATE = ${o.collation.trim()}`
    if (o.autoIncrement?.trim()) sql += ` AUTO_INCREMENT = ${Number(o.autoIncrement)}`
    if (t.comment) sql += ` COMMENT = ${str(d, t.comment)}`
  }
  statements.push(sql)
  if (d !== 'mysql') {
    const tc = commentStatement(d, '', t.comment, schema, name)
    if (tc) statements.push(tc)
    for (const c of cols) {
      const cc = commentStatement(d, '', c.comment, schema, name, c.name)
      if (cc) statements.push(cc)
    }
  }
  for (const idx of t.indexes) if (!idx.deleted && indexReady(idx)) statements.push(createIndex(d, idx, name, schema))
  for (const tr of t.triggers) {
    if (tr.deleted) continue
    statements.push(...triggerStatements(d, tr.sql))
    if (!tr.enabled) {
      const off = toggleTrigger(d, tr.name, false, name, schema)
      if (off) statements.push(off)
    }
  }
  if (d === 'sqlite' && t.comment) warnings.push('SQLite has no table or column comments: ignored.')
  return { statements, warnings }
}

function alterTable(d: StructureDialect, t: TableDraft): StructureDdl {
  const statements: string[] = []
  const warnings: string[] = []
  const schema = t.schema
  const original = t.originalName!
  let table = original
  const tbl = () => qname(d, schema, table)
  const push = (s: string | null) => { if (s) statements.push(s) }
  const rebuild = (what: string) => warnings.push(`SQLite cannot ${what} without rebuilding the table: not applied.`)

  // Table rename first: everything after targets the new name.
  const newName = t.name.trim()
  if (newName && newName !== original) {
    if (d === 'mssql') push(`EXEC sp_rename ${str(d, `${schema ? qi(d, schema) + '.' : ''}${qi(d, original)}`)}, ${str(d, newName)}`)
    else push(`ALTER TABLE ${tbl()} RENAME TO ${qi(d, newName)}`)
    table = newName
  }

  // Triggers, foreign keys and indexes that go away or get rebuilt.
  const triggerRebuilt = (tr: TriggerDraft) => tr.originalName !== null && !tr.deleted && tr.sql.trim() !== tr.originalSql.trim()
  for (const tr of t.triggers) {
    if (tr.originalName !== null && (tr.deleted || triggerRebuilt(tr))) push(dropTrigger(d, tr.originalName, table, schema))
  }
  const fkRebuilt = (fk: ForeignKeyDraft) => fk.originalName !== null && !fk.deleted && foreignKeyChanged(fk) && fkReady(fk)
  for (const fk of t.foreignKeys) {
    if (fk.originalName === null || !(fk.deleted || fkRebuilt(fk))) continue
    if (d === 'sqlite') { rebuild(`drop the foreign key ${fk.originalName}`); continue }
    push(`ALTER TABLE ${tbl()} DROP ${d === 'mysql' ? 'FOREIGN KEY' : 'CONSTRAINT'} ${qi(d, fk.originalName)}`)
  }
  const idxRebuilt = (i: IndexDraft) => i.originalName !== null && !i.deleted && !i.expression && indexChanged(i) && indexReady(i)
  for (const idx of t.indexes) {
    if (idx.originalName === null || !(idx.deleted || idxRebuilt(idx))) continue
    push(dropIndex(d, idx, idx.originalName, table, schema, warnings))
  }

  // Primary key: dropped before its columns can go.
  const alive = t.columns.filter((c) => !c.deleted)
  const originalPk = t.columns.filter((c) => c.originalName !== null && c.original?.primaryKey).map((c) => c.originalName!)
  const newPk = alive.filter((c) => c.primaryKey)
  const pkChanged = originalPk.length !== newPk.length
    || t.columns.some((c) => c.original?.primaryKey && (c.deleted || !c.primaryKey))
    || newPk.some((c) => c.originalName === null || !c.original?.primaryKey)
  if (pkChanged && originalPk.length > 0) {
    if (d === 'sqlite') rebuild('change the primary key')
    else if (d === 'mysql') push(`ALTER TABLE ${tbl()} DROP PRIMARY KEY`)
    else push(`ALTER TABLE ${tbl()} DROP CONSTRAINT ${qi(d, t.primaryKeyName || (d === 'postgresql' ? `${original}_pkey` : `PK_${original}`))}`)
  } else if (pkChanged && d === 'sqlite') rebuild('change the primary key')

  // Dropped columns.
  for (const c of t.columns) {
    if (!c.deleted || c.originalName === null) continue
    if (d === 'mssql' && c.original?.defaultConstraint) push(`ALTER TABLE ${tbl()} DROP CONSTRAINT ${qi(d, c.original.defaultConstraint)}`)
    push(`ALTER TABLE ${tbl()} DROP COLUMN ${qi(d, c.originalName)}`)
  }

  // Renamed columns.
  for (const c of alive) {
    if (c.originalName === null || c.name === c.originalName || !c.name.trim()) continue
    if (d === 'mssql') push(`EXEC sp_rename ${str(d, `${schema ? qi(d, schema) + '.' : ''}${qi(d, table)}.${qi(d, c.originalName)}`)}, ${str(d, c.name)}, N'COLUMN'`)
    else push(`ALTER TABLE ${tbl()} RENAME COLUMN ${qi(d, c.originalName)} TO ${qi(d, c.name)}`)
  }

  // New columns (MySQL places them).
  const ordered = alive.filter((c) => c.name.trim())
  for (const c of ordered) {
    if (c.originalName !== null) continue
    if (d === 'oracle') push(`ALTER TABLE ${tbl()} ADD (${columnDef(d, c, table)})`)
    else if (d === 'mssql') push(`ALTER TABLE ${tbl()} ADD ${columnDef(d, c, table)}`)
    else {
      let sql = `ALTER TABLE ${tbl()} ADD COLUMN ${columnDef(d, c, table)}`
      if (d === 'mysql') {
        const at = ordered.indexOf(c)
        sql += at === 0 ? ' FIRST' : ` AFTER ${qi(d, ordered[at - 1]!.name)}`
      }
      if (d === 'sqlite' && c.identity) warnings.push(`SQLite cannot add the auto-increment column ${c.name}: identity ignored.`)
      push(sql)
    }
    if (d === 'postgresql' || d === 'oracle' || d === 'mssql') push(commentStatement(d, '', c.comment, schema, table, c.name))
  }

  // Changed columns.
  const existingOrder = ordered.filter((c) => c.originalName !== null).map((c) => c.originalName!)
  const originalOrder = (t.originalOrder ?? existingOrder).filter((n) => existingOrder.includes(n))
  const reordered = d === 'mysql' && !sameList(existingOrder, originalOrder)
  for (const c of ordered) {
    if (c.originalName === null || !c.original) continue
    const o = c.original
    const changed = columnSpecChanged(c)
    if (d === 'mysql') {
      if (!changed && !reordered) continue
      let sql = `ALTER TABLE ${tbl()} MODIFY COLUMN ${columnDef(d, c, table)}`
      if (reordered) {
        const at = ordered.indexOf(c)
        sql += at === 0 ? ' FIRST' : ` AFTER ${qi(d, ordered[at - 1]!.name)}`
      }
      push(sql)
      continue
    }
    if (!changed) continue
    const col = qi(d, c.name)
    const typeChanged = c.dataType.trim() !== o.dataType.trim()
    const nullChanged = c.nullable !== o.nullable
    const defaultChanged = c.defaultValue.trim() !== o.defaultValue.trim()
    const identityChanged = c.identity !== o.identity
    switch (d) {
      case 'postgresql':
        if (typeChanged) push(`ALTER TABLE ${tbl()} ALTER COLUMN ${col} TYPE ${c.dataType.trim()} USING ${col}::${c.dataType.trim()}`)
        if (identityChanged && !c.identity) push(`ALTER TABLE ${tbl()} ALTER COLUMN ${col} DROP IDENTITY IF EXISTS`)
        if (defaultChanged) push(c.defaultValue.trim() ? `ALTER TABLE ${tbl()} ALTER COLUMN ${col} SET DEFAULT ${c.defaultValue.trim()}` : `ALTER TABLE ${tbl()} ALTER COLUMN ${col} DROP DEFAULT`)
        if (identityChanged && c.identity) push(`ALTER TABLE ${tbl()} ALTER COLUMN ${col} ADD GENERATED BY DEFAULT AS IDENTITY`)
        if (nullChanged) push(`ALTER TABLE ${tbl()} ALTER COLUMN ${col} ${c.nullable ? 'DROP' : 'SET'} NOT NULL`)
        break
      case 'mssql': {
        const dc = o.defaultConstraint ?? null
        // A default constraint blocks ALTER COLUMN: dropped, then put back.
        const dropDefault = !!dc && (defaultChanged || typeChanged || nullChanged)
        if (dropDefault) push(`ALTER TABLE ${tbl()} DROP CONSTRAINT ${qi(d, dc!)}`)
        if (typeChanged || nullChanged) push(`ALTER TABLE ${tbl()} ALTER COLUMN ${col} ${c.dataType.trim()} ${c.nullable ? 'NULL' : 'NOT NULL'}`)
        if (c.defaultValue.trim() && (dropDefault || (defaultChanged && !dc))) {
          push(`ALTER TABLE ${tbl()} ADD CONSTRAINT ${qi(d, dc ?? defaultConstraintName(table, c.name))} DEFAULT ${c.defaultValue.trim()} FOR ${col}`)
        }
        if (identityChanged) warnings.push(`SQL Server cannot add or remove IDENTITY on the existing column ${c.name}: not applied.`)
        break
      }
      case 'oracle': {
        const parts: string[] = []
        if (typeChanged) parts.push(c.dataType.trim())
        if (defaultChanged) parts.push(`DEFAULT ${c.defaultValue.trim() || 'NULL'}`)
        if (nullChanged) parts.push(c.nullable ? 'NULL' : 'NOT NULL')
        if (parts.length) push(`ALTER TABLE ${tbl()} MODIFY (${col} ${parts.join(' ')})`)
        if (identityChanged) warnings.push(`Oracle cannot add or remove IDENTITY on the existing column ${c.name}: not applied.`)
        break
      }
      case 'sqlite':
        if (typeChanged || nullChanged || defaultChanged || identityChanged) rebuild(`change the type, nullability or default of ${c.name}`)
        break
    }
    if (c.comment !== o.comment && d !== 'sqlite') push(commentStatement(d, o.comment, c.comment, schema, table, c.name))
  }

  // New primary key.
  if (pkChanged && newPk.length > 0 && d !== 'sqlite') {
    const constraint = d === 'mssql' ? `CONSTRAINT ${qi(d, t.primaryKeyName || `PK_${table}`)} ` : ''
    push(`ALTER TABLE ${tbl()} ADD ${constraint}PRIMARY KEY (${list(d, newPk.map((c) => c.name))})`)
  }

  // New and rebuilt indexes.
  for (const idx of t.indexes) {
    if (idx.deleted || idx.expression || !indexReady(idx)) continue
    if (idx.originalName === null || idxRebuilt(idx)) push(createIndex(d, idx, table, schema))
  }

  // New and rebuilt foreign keys.
  for (const fk of t.foreignKeys) {
    if (fk.deleted || !fkReady(fk) || (fk.originalName !== null && !fkRebuilt(fk))) continue
    if (d === 'sqlite') { rebuild(`add the foreign key ${fk.name}`); continue }
    fkWarnings(d, fk, warnings)
    push(`ALTER TABLE ${tbl()} ADD ${fkClause(d, fk, schema)}`)
  }

  // Table comment.
  if (t.comment !== t.originalComment) {
    if (d === 'sqlite') warnings.push('SQLite has no table comments: not applied.')
    else push(commentStatement(d, t.originalComment, t.comment, schema, table))
  }

  // New and rebuilt triggers, then the enabled state.
  for (const tr of t.triggers) {
    if (tr.deleted) continue
    const created = tr.originalName === null || triggerRebuilt(tr)
    if (created) statements.push(...triggerStatements(d, tr.sql))
    const wanted = tr.enabled
    const current = created ? true : tr.originalEnabled
    if (wanted !== current) {
      const s = toggleTrigger(d, tr.name || tr.originalName || '', wanted, table, schema)
      if (s) push(s)
      else warnings.push(`${d === 'mysql' ? 'MySQL' : 'SQLite'} triggers cannot be disabled.`)
    }
  }

  // Options (only what was filled in).
  const o = t.options ?? {}
  if (d === 'postgresql') {
    if (o.fillFactor?.trim()) push(`ALTER TABLE ${tbl()} SET (fillfactor = ${Number(o.fillFactor)})`)
    if (o.tablespace?.trim()) push(`ALTER TABLE ${tbl()} SET TABLESPACE ${qi(d, o.tablespace.trim())}`)
  }
  if (d === 'mysql') {
    const parts: string[] = []
    if (o.engine?.trim()) parts.push(`ENGINE = ${o.engine.trim()}`)
    if (o.charset?.trim()) parts.push(`CONVERT TO CHARACTER SET ${o.charset.trim()}${o.collation?.trim() ? ` COLLATE ${o.collation.trim()}` : ''}`)
    else if (o.collation?.trim()) parts.push(`COLLATE = ${o.collation.trim()}`)
    if (o.autoIncrement?.trim()) parts.push(`AUTO_INCREMENT = ${Number(o.autoIncrement)}`)
    if (parts.length) push(`ALTER TABLE ${tbl()} ${parts.join(', ')}`)
  }

  return { statements, warnings }
}

/** Preview text: statements separated by `;` (PL/SQL blocks keep their own). */
export function previewDdl(statements: string[]): string {
  return statements.map((s) => (/;\s*$/.test(s) ? s : `${s};`)).join('\n\n')
}

/** SQL shown in the trigger editor for an existing trigger. */
export function triggerSource(d: StructureDialect, tr: TableStructure['triggers'][number]): string {
  const def = (tr.definition ?? '').trim()
  if (d === 'postgresql' && tr.functionDefinition) {
    const end = (s: string) => (/;\s*$/.test(s) ? s : `${s};`)
    return `${end(tr.functionDefinition.trim())}\n\n${end(def)}`
  }
  return def
}

/** What the editor starts from for an existing table. */
export function draftFromStructure(d: StructureDialect, s: TableStructure, comment = ''): TableDraft {
  const columns: ColumnDraft[] = s.columns.map((c) => {
    const spec: ColumnSpec = {
      name: c.name,
      dataType: c.dataType,
      nullable: c.nullable,
      defaultValue: c.default ?? '',
      identity: c.identity,
      comment: c.comment ?? '',
    }
    return { ...spec, originalName: c.name, primaryKey: c.primaryKey, deleted: false, original: { ...spec, primaryKey: c.primaryKey, defaultConstraint: c.defaultConstraint } }
  })
  const indexes: IndexDraft[] = s.indexes.filter((i) => !i.primary).map((i) => {
    const spec: IndexSpec = {
      name: i.name,
      columns: i.columns,
      unique: i.unique,
      method: i.method ?? '',
      where: i.where ?? '',
      include: i.include,
    }
    return { ...spec, originalName: i.name, deleted: false, constraint: i.constraint, expression: i.expression, original: { ...spec } }
  })
  const foreignKeys: ForeignKeyDraft[] = s.foreignKeys.map((f) => {
    const spec: ForeignKeySpec = {
      name: f.name,
      columns: f.columns,
      referencedSchema: f.referencedSchema && f.referencedSchema !== s.schema ? f.referencedSchema : '',
      referencedTable: f.referencedTable,
      referencedColumns: f.referencedColumns,
      onDelete: normalizeAction(f.onDelete),
      onUpdate: normalizeAction(f.onUpdate),
    }
    return { ...spec, originalName: f.name, deleted: false, original: { ...spec } }
  })
  const triggers: TriggerDraft[] = s.triggers.map((tr) => {
    const sql = triggerSource(d, tr)
    return { originalName: tr.name, name: tr.name, sql, originalSql: sql, enabled: tr.enabled, originalEnabled: tr.enabled, deleted: false }
  })
  const tableComment = comment
  return {
    originalName: s.name,
    name: s.name,
    schema: d === 'mysql' || d === 'sqlite' ? null : s.schema,
    comment: tableComment,
    originalComment: tableComment,
    primaryKeyName: s.primaryKey?.name ?? null,
    columns,
    indexes,
    foreignKeys,
    triggers,
    options: {},
    originalOrder: s.columns.map((c) => c.name),
  }
}
