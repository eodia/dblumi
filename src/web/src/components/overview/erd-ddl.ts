import type { DbDriver } from '@/api/connections'
import { dropStatement, quoteIdent, tableRef } from '@/lib/query-dialect'

/**
 * DDL written by the editable ERD, for the dialects it supports (PostgreSQL,
 * MySQL, SQLite, SQL Server, Oracle). Pure: every function returns the
 * statements to preview and run, or throws `UnsupportedDdl` when the dialect
 * cannot do it in place (SQLite rebuilds a table to change a column or a key).
 */

export const ERD_DRIVERS: DbDriver[] = ['postgresql', 'mysql', 'sqlite', 'mssql', 'oracle']

export const isErdEditable = (driver: DbDriver | undefined): boolean => !!driver && ERD_DRIVERS.includes(driver)

export type UnsupportedReason = 'sqliteAlterColumn' | 'sqliteForeignKey' | 'mssqlDropDefault'

export class UnsupportedDdl extends Error {
  constructor(public readonly reason: UnsupportedReason) {
    super(reason)
    this.name = 'UnsupportedDdl'
  }
}

export type ColumnDef = {
  name: string
  type: string
  nullable: boolean
  /** SQL expression written as is (`0`, `'draft'`, `CURRENT_TIMESTAMP`); empty for none. */
  defaultValue: string
  primaryKey: boolean
}

export type FkAction = 'NO ACTION' | 'RESTRICT' | 'CASCADE' | 'SET NULL' | 'SET DEFAULT'

export type ForeignKeyDef = {
  name: string
  table: string
  columns: string[]
  refTable: string
  refColumns: string[]
  onDelete: FkAction
  onUpdate: FkAction
}

/** Referential actions each dialect accepts (Oracle: no ON UPDATE at all). */
export function fkActions(driver: DbDriver | undefined, event: 'delete' | 'update'): FkAction[] {
  switch (driver) {
    case 'oracle': return event === 'delete' ? ['NO ACTION', 'CASCADE', 'SET NULL'] : []
    case 'mssql': return ['NO ACTION', 'CASCADE', 'SET NULL', 'SET DEFAULT']
    case 'mysql': return ['NO ACTION', 'RESTRICT', 'CASCADE', 'SET NULL']
    default: return ['NO ACTION', 'RESTRICT', 'CASCADE', 'SET NULL', 'SET DEFAULT']
  }
}

/** Usual column types, offered as suggestions (any type can be typed). */
export function commonTypes(driver: DbDriver | undefined): string[] {
  switch (driver) {
    case 'mysql': return ['INT', 'BIGINT', 'DECIMAL(10,2)', 'DOUBLE', 'VARCHAR(255)', 'TEXT', 'BOOLEAN', 'DATE', 'DATETIME', 'TIMESTAMP', 'JSON', 'BLOB']
    case 'sqlite': return ['INTEGER', 'REAL', 'NUMERIC', 'TEXT', 'BLOB']
    case 'mssql': return ['INT', 'BIGINT', 'DECIMAL(10,2)', 'FLOAT', 'NVARCHAR(255)', 'NVARCHAR(MAX)', 'BIT', 'DATE', 'DATETIME2', 'UNIQUEIDENTIFIER', 'VARBINARY(MAX)']
    case 'oracle': return ['NUMBER', 'NUMBER(10)', 'NUMBER(10,2)', 'VARCHAR2(255)', 'CLOB', 'DATE', 'TIMESTAMP', 'BLOB', 'RAW(16)']
    default: return ['integer', 'bigint', 'serial', 'numeric(10,2)', 'double precision', 'varchar(255)', 'text', 'boolean', 'date', 'timestamp', 'timestamptz', 'uuid', 'jsonb', 'bytea']
  }
}

const q = (driver: DbDriver | undefined, name: string) => quoteIdent(driver, name.trim())
const t = (driver: DbDriver | undefined, table: string) => tableRef(driver, table.trim())

/** `name type [DEFAULT x] [NOT] NULL` — DEFAULT first, as Oracle requires. */
function columnDefinition(driver: DbDriver | undefined, c: ColumnDef, inlinePk = false): string {
  const parts = [q(driver, c.name), c.type.trim()]
  if (c.defaultValue.trim()) parts.push(`DEFAULT ${c.defaultValue.trim()}`)
  if (!c.nullable || c.primaryKey) parts.push('NOT NULL')
  // SQL Server's default nullability depends on session settings: say it.
  else if (driver === 'mssql') parts.push('NULL')
  if (inlinePk) parts.push('PRIMARY KEY')
  return parts.join(' ')
}

export function createTableSql(driver: DbDriver | undefined, table: string, columns: ColumnDef[]): string[] {
  const cols = columns.filter((c) => c.name.trim() && c.type.trim())
  const pk = cols.filter((c) => c.primaryKey)
  const lines = cols.map((c) => `  ${columnDefinition(driver, c)}`)
  if (pk.length > 0) lines.push(`  PRIMARY KEY (${pk.map((c) => q(driver, c.name)).join(', ')})`)
  return [`CREATE TABLE ${t(driver, table)} (\n${lines.join(',\n')}\n)`]
}

export function addColumnSql(driver: DbDriver | undefined, table: string, column: ColumnDef): string[] {
  const def = columnDefinition(driver, { ...column, primaryKey: false })
  switch (driver) {
    case 'oracle': return [`ALTER TABLE ${t(driver, table)} ADD (${def})`]
    case 'mssql': return [`ALTER TABLE ${t(driver, table)} ADD ${def}`]
    default: return [`ALTER TABLE ${t(driver, table)} ADD COLUMN ${def}`]
  }
}

export function dropColumnSql(driver: DbDriver | undefined, table: string, column: string): string[] {
  return [`ALTER TABLE ${t(driver, table)} DROP COLUMN ${q(driver, column)}`]
}

/** What the column edit dialog knows: the API does not report defaults, so a default is kept, set or dropped. */
export type ColumnChange = {
  name: string
  type: string
  nullable: boolean
  defaultChange: { kind: 'keep' } | { kind: 'set'; value: string } | { kind: 'drop' }
}

/** `sp_rename` takes the object name as a string: `schema.table.column`. */
function mssqlRename(table: string, from: string, to: string): string {
  const lit = (s: string) => `N'${s.replace(/'/g, "''")}'`
  return `EXEC sp_rename ${lit(`${table}.${from}`)}, ${lit(to)}, 'COLUMN'`
}

/**
 * Statements turning column `before` into `after` (rename, type, nullability,
 * default). Returns [] when nothing changed.
 */
export function alterColumnSql(
  driver: DbDriver | undefined,
  table: string,
  before: { name: string; type: string; nullable: boolean },
  after: ColumnChange,
): string[] {
  const tbl = t(driver, table)
  const renamed = after.name.trim() !== before.name
  const typeChanged = after.type.trim() !== '' && after.type.trim().toLowerCase() !== before.type.trim().toLowerCase()
  const nullChanged = after.nullable !== before.nullable
  const dflt = after.defaultChange
  const dfltChanged = dflt.kind !== 'keep'
  const col = q(driver, after.name)
  const type = after.type.trim() || before.type
  const out: string[] = []

  if (renamed) {
    out.push(driver === 'mssql'
      ? mssqlRename(table, before.name, after.name.trim())
      : `ALTER TABLE ${tbl} RENAME COLUMN ${q(driver, before.name)} TO ${col}`)
  }
  if (!typeChanged && !nullChanged && !dfltChanged) return out
  if (driver === 'sqlite') throw new UnsupportedDdl('sqliteAlterColumn')

  switch (driver) {
    case 'mysql': {
      // MODIFY restates the whole column: an unknown default is lost unless set again.
      if (typeChanged || nullChanged) {
        const d = dflt.kind === 'set' ? ` DEFAULT ${dflt.value.trim()}` : ''
        out.push(`ALTER TABLE ${tbl} MODIFY COLUMN ${col} ${type}${d} ${after.nullable ? 'NULL' : 'NOT NULL'}`)
      } else if (dflt.kind === 'set') out.push(`ALTER TABLE ${tbl} ALTER COLUMN ${col} SET DEFAULT ${dflt.value.trim()}`)
      else out.push(`ALTER TABLE ${tbl} ALTER COLUMN ${col} DROP DEFAULT`)
      return out
    }
    case 'mssql': {
      if (typeChanged || nullChanged) out.push(`ALTER TABLE ${tbl} ALTER COLUMN ${col} ${type} ${after.nullable ? 'NULL' : 'NOT NULL'}`)
      if (dflt.kind === 'set') out.push(`ALTER TABLE ${tbl} ADD DEFAULT ${dflt.value.trim()} FOR ${col}`)
      // A default is a named constraint in SQL Server: dropping it needs that name.
      if (dflt.kind === 'drop') throw new UnsupportedDdl('mssqlDropDefault')
      return out
    }
    case 'oracle': {
      const parts: string[] = []
      if (typeChanged) parts.push(type)
      if (dflt.kind === 'set') parts.push(`DEFAULT ${dflt.value.trim()}`)
      if (dflt.kind === 'drop') parts.push('DEFAULT NULL')
      if (nullChanged) parts.push(after.nullable ? 'NULL' : 'NOT NULL')
      out.push(`ALTER TABLE ${tbl} MODIFY (${col} ${parts.join(' ')})`)
      return out
    }
    default: {
      const actions: string[] = []
      if (typeChanged) actions.push(`ALTER COLUMN ${col} TYPE ${type}`)
      if (nullChanged) actions.push(`ALTER COLUMN ${col} ${after.nullable ? 'DROP' : 'SET'} NOT NULL`)
      if (dflt.kind === 'set') actions.push(`ALTER COLUMN ${col} SET DEFAULT ${dflt.value.trim()}`)
      if (dflt.kind === 'drop') actions.push(`ALTER COLUMN ${col} DROP DEFAULT`)
      out.push(`ALTER TABLE ${tbl} ${actions.join(', ')}`)
      return out
    }
  }
}

/** Default constraint name: `fk_<table>_<columns>`. */
export function defaultFkName(table: string, columns: string[]): string {
  const bare = table.slice(table.lastIndexOf('.') + 1)
  return `fk_${bare}_${columns.join('_')}`.replace(/[^A-Za-z0-9_]/g, '_').slice(0, 60)
}

export function addForeignKeySql(driver: DbDriver | undefined, fk: ForeignKeyDef): string[] {
  if (driver === 'sqlite') throw new UnsupportedDdl('sqliteForeignKey')
  const cols = fk.columns.map((c) => q(driver, c)).join(', ')
  const refs = fk.refColumns.map((c) => q(driver, c)).join(', ')
  let sql = `ALTER TABLE ${t(driver, fk.table)} ADD CONSTRAINT ${q(driver, fk.name)} FOREIGN KEY (${cols}) REFERENCES ${t(driver, fk.refTable)} (${refs})`
  // NO ACTION is everyone's default: leave it out (Oracle cannot even spell it).
  if (fk.onDelete !== 'NO ACTION' && fkActions(driver, 'delete').includes(fk.onDelete)) sql += ` ON DELETE ${fk.onDelete}`
  if (fk.onUpdate !== 'NO ACTION' && fkActions(driver, 'update').includes(fk.onUpdate)) sql += ` ON UPDATE ${fk.onUpdate}`
  return [sql]
}

export function dropForeignKeySql(driver: DbDriver | undefined, table: string, name: string): string[] {
  if (driver === 'sqlite') throw new UnsupportedDdl('sqliteForeignKey')
  const kw = driver === 'mysql' ? 'FOREIGN KEY' : 'CONSTRAINT'
  return [`ALTER TABLE ${t(driver, table)} DROP ${kw} ${q(driver, name)}`]
}

export function dropTableSql(driver: DbDriver | undefined, table: string): string[] {
  return [dropStatement(driver, 'table', table)]
}
