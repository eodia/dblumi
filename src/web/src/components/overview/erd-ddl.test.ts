import { describe, it, expect } from 'vitest'
import {
  addColumnSql,
  addForeignKeySql,
  alterColumnSql,
  createTableSql,
  defaultFkName,
  dropColumnSql,
  dropForeignKeySql,
  dropTableSql,
  fkActions,
  isErdEditable,
  UnsupportedDdl,
  type ColumnDef,
  type ForeignKeyDef,
} from './erd-ddl'

const c = (name: string, type: string, extra: Partial<ColumnDef> = {}): ColumnDef => ({ name, type, nullable: true, defaultValue: '', primaryKey: false, ...extra })

describe('createTableSql', () => {
  const cols = [
    c('id', 'integer', { primaryKey: true, nullable: false }),
    c('name', 'varchar(100)', { nullable: false, defaultValue: "'x'" }),
    c('note', 'text'),
    c('', 'text'), // blank rows are ignored
  ]

  it('writes columns, DEFAULT before NOT NULL, and a table PRIMARY KEY', () => {
    expect(createTableSql('postgresql', 'users', cols)).toEqual([
      "CREATE TABLE users (\n  id integer NOT NULL,\n  name varchar(100) DEFAULT 'x' NOT NULL,\n  note text,\n  PRIMARY KEY (id)\n)",
    ])
  })

  it('spells NULL on SQL Server and quotes per dialect', () => {
    expect(createTableSql('mssql', 'dbo.Order', [c('Key', 'INT', { primaryKey: true }), c('Label', 'NVARCHAR(10)')])[0])
      .toBe('CREATE TABLE dbo.[Order] (\n  [Key] INT NOT NULL,\n  Label NVARCHAR(10) NULL,\n  PRIMARY KEY ([Key])\n)')
    expect(createTableSql('mysql', 'order', [c('id', 'INT', { primaryKey: true })])[0])
      .toBe('CREATE TABLE `order` (\n  id INT NOT NULL,\n  PRIMARY KEY (id)\n)')
    expect(createTableSql('oracle', 'ITEMS', [c('ID', 'NUMBER', { primaryKey: true }), c('label', 'VARCHAR2(10)')])[0])
      .toBe('CREATE TABLE ITEMS (\n  ID NUMBER NOT NULL,\n  "label" VARCHAR2(10),\n  PRIMARY KEY (ID)\n)')
  })

  it('handles composite keys and schema-qualified names', () => {
    expect(createTableSql('postgresql', 'sales.Lines', [c('a', 'int', { primaryKey: true }), c('b', 'int', { primaryKey: true })])[0])
      .toBe('CREATE TABLE sales."Lines" (\n  a int NOT NULL,\n  b int NOT NULL,\n  PRIMARY KEY (a, b)\n)')
  })
})

describe('add / drop column', () => {
  it('uses each dialect ADD syntax', () => {
    const col = c('age', 'int', { nullable: false, defaultValue: '0' })
    expect(addColumnSql('postgresql', 'users', col)).toEqual(['ALTER TABLE users ADD COLUMN age int DEFAULT 0 NOT NULL'])
    expect(addColumnSql('mysql', 'users', col)).toEqual(['ALTER TABLE users ADD COLUMN age int DEFAULT 0 NOT NULL'])
    expect(addColumnSql('sqlite', 'users', col)).toEqual(['ALTER TABLE users ADD COLUMN age int DEFAULT 0 NOT NULL'])
    expect(addColumnSql('mssql', 'users', col)).toEqual(['ALTER TABLE users ADD age int DEFAULT 0 NOT NULL'])
    expect(addColumnSql('oracle', 'USERS', c('AGE', 'NUMBER'))).toEqual(['ALTER TABLE USERS ADD (AGE NUMBER)'])
  })

  it('drops a column', () => {
    expect(dropColumnSql('mssql', 'users', 'user')).toEqual(['ALTER TABLE users DROP COLUMN [user]'])
    expect(dropTableSql('postgresql', 'public.User')).toEqual(['DROP TABLE public."User"'])
  })
})

describe('alterColumnSql', () => {
  const before = { name: 'qty', type: 'int', nullable: true }

  it('renames only', () => {
    const after = { name: 'quantity', type: 'int', nullable: true, defaultChange: { kind: 'keep' as const } }
    expect(alterColumnSql('postgresql', 'items', before, after)).toEqual(['ALTER TABLE items RENAME COLUMN qty TO quantity'])
    expect(alterColumnSql('sqlite', 'items', before, after)).toEqual(['ALTER TABLE items RENAME COLUMN qty TO quantity'])
    expect(alterColumnSql('mssql', 'dbo.items', before, after)).toEqual(["EXEC sp_rename N'dbo.items.qty', N'quantity', 'COLUMN'"])
    expect(alterColumnSql('postgresql', 'items', before, { ...after, name: 'qty' })).toEqual([])
  })

  it('changes type, nullability and default on PostgreSQL in one statement', () => {
    expect(alterColumnSql('postgresql', 'items', before, { name: 'qty', type: 'bigint', nullable: false, defaultChange: { kind: 'set', value: '1' } }))
      .toEqual(['ALTER TABLE items ALTER COLUMN qty TYPE bigint, ALTER COLUMN qty SET NOT NULL, ALTER COLUMN qty SET DEFAULT 1'])
    expect(alterColumnSql('postgresql', 'items', before, { name: 'qty', type: 'int', nullable: true, defaultChange: { kind: 'drop' } }))
      .toEqual(['ALTER TABLE items ALTER COLUMN qty DROP DEFAULT'])
  })

  it('restates the column on MySQL and renames first', () => {
    expect(alterColumnSql('mysql', 'items', before, { name: 'n', type: 'bigint', nullable: false, defaultChange: { kind: 'set', value: '0' } }))
      .toEqual(['ALTER TABLE items RENAME COLUMN qty TO n', 'ALTER TABLE items MODIFY COLUMN n bigint DEFAULT 0 NOT NULL'])
    expect(alterColumnSql('mysql', 'items', before, { name: 'qty', type: 'int', nullable: true, defaultChange: { kind: 'set', value: '5' } }))
      .toEqual(['ALTER TABLE items ALTER COLUMN qty SET DEFAULT 5'])
  })

  it('uses ALTER COLUMN / ADD DEFAULT on SQL Server', () => {
    expect(alterColumnSql('mssql', 'items', before, { name: 'qty', type: 'int', nullable: false, defaultChange: { kind: 'set', value: '0' } }))
      .toEqual(['ALTER TABLE items ALTER COLUMN qty int NOT NULL', 'ALTER TABLE items ADD DEFAULT 0 FOR qty'])
    expect(() => alterColumnSql('mssql', 'items', before, { name: 'qty', type: 'int', nullable: true, defaultChange: { kind: 'drop' } }))
      .toThrow(UnsupportedDdl)
  })

  it('uses MODIFY (…) on Oracle', () => {
    const b = { name: 'QTY', type: 'NUMBER', nullable: false }
    expect(alterColumnSql('oracle', 'ITEMS', b, { name: 'QTY', type: 'NUMBER(10)', nullable: true, defaultChange: { kind: 'drop' } }))
      .toEqual(['ALTER TABLE ITEMS MODIFY (QTY NUMBER(10) DEFAULT NULL NULL)'])
  })

  it('refuses in-place changes on SQLite', () => {
    expect(() => alterColumnSql('sqlite', 'items', before, { name: 'qty', type: 'text', nullable: true, defaultChange: { kind: 'keep' } }))
      .toThrow(UnsupportedDdl)
  })
})

describe('foreign keys', () => {
  const fk: ForeignKeyDef = {
    name: 'fk_orders_customer_id', table: 'orders', columns: ['customer_id'], refTable: 'customers', refColumns: ['id'], onDelete: 'CASCADE', onUpdate: 'RESTRICT',
  }

  it('adds a constraint with the actions the dialect knows', () => {
    expect(addForeignKeySql('postgresql', fk)).toEqual([
      'ALTER TABLE orders ADD CONSTRAINT fk_orders_customer_id FOREIGN KEY (customer_id) REFERENCES customers (id) ON DELETE CASCADE ON UPDATE RESTRICT',
    ])
    // SQL Server has no RESTRICT, Oracle no ON UPDATE.
    expect(addForeignKeySql('mssql', fk)[0]).toMatch(/ON DELETE CASCADE$/)
    expect(addForeignKeySql('oracle', { ...fk, onUpdate: 'CASCADE' })[0]).toMatch(/ON DELETE CASCADE$/)
    expect(addForeignKeySql('mysql', { ...fk, onDelete: 'NO ACTION', onUpdate: 'NO ACTION' })[0])
      .toBe('ALTER TABLE orders ADD CONSTRAINT fk_orders_customer_id FOREIGN KEY (customer_id) REFERENCES customers (id)')
    expect(() => addForeignKeySql('sqlite', fk)).toThrow(UnsupportedDdl)
  })

  it('drops a constraint', () => {
    expect(dropForeignKeySql('mysql', 'orders', 'fk1')).toEqual(['ALTER TABLE orders DROP FOREIGN KEY fk1'])
    expect(dropForeignKeySql('postgresql', 'orders', 'FK1')).toEqual(['ALTER TABLE orders DROP CONSTRAINT "FK1"'])
    expect(dropForeignKeySql('oracle', 'ORDERS', 'FK1')).toEqual(['ALTER TABLE ORDERS DROP CONSTRAINT FK1'])
    expect(() => dropForeignKeySql('sqlite', 'orders', 'fk1')).toThrow(UnsupportedDdl)
  })

  it('names and limits actions', () => {
    expect(defaultFkName('sales.order lines', ['a', 'b'])).toBe('fk_order_lines_a_b')
    expect(fkActions('oracle', 'update')).toEqual([])
    expect(fkActions('mssql', 'delete')).not.toContain('RESTRICT')
    expect(isErdEditable('trino')).toBe(false)
    expect(isErdEditable('sqlite')).toBe(true)
  })
})
