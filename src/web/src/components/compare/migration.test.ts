import { describe, expect, it } from 'vitest'
import type { CompareStatement } from '@/api/compare'
import { countByKind, defaultSelection, hasDanger, risky, sqlFileName, statementsOf, toSqlScript } from './migration'

const st = (id: string, over: Partial<CompareStatement> = {}): CompareStatement => ({
  id, sql: `CREATE TABLE ${id} (id INT)`, kind: 'create_table', object: `public.${id}`, commented: false, risk: null, ...over,
})

describe('migration helpers', () => {
  it('falls back on the whole script as one statement', () => {
    const s = [st('a')]
    expect(statementsOf({ script: 'x', statements: s })).toBe(s)
    expect(statementsOf({ script: '-- No difference\n' })).toEqual([])
    const one = statementsOf({ script: '-- header\nCREATE TABLE a (id INT);\n' })
    expect(one).toHaveLength(1)
    expect(one[0]).toMatchObject({ id: 'script', sql: '-- header\nCREATE TABLE a (id INT);', commented: false })
  })

  it('selects the executable statements and counts kinds', () => {
    const s = [st('a'), st('b', { kind: 'drop_table', commented: true }), st('c')]
    expect([...defaultSelection(s)]).toEqual(['a', 'c'])
    expect(countByKind(s)).toEqual([['create_table', 2], ['drop_table', 1]])
  })

  it('orders risks by severity and detects danger', () => {
    const s = [
      st('a', { risk: { level: 'info', message: 'i' } }),
      st('b', { risk: { level: 'danger', message: 'd' } }),
      st('c'),
      st('d', { risk: { level: 'warning', message: 'w' } }),
    ]
    expect(risky(s).map((x) => x.id)).toEqual(['b', 'd', 'a'])
    expect(hasDanger(s)).toBe(true)
    expect(hasDanger([st('a')])).toBe(false)
  })

  it('exports a .sql script with risks and commented statements', () => {
    const s = [
      st('a', { sql: 'ALTER TABLE a\nDROP COLUMN x;', risk: { level: 'danger', message: 'Perte\nde données' } }),
      st('b', { sql: 'DROP TABLE b', commented: true }),
    ]
    expect(toSqlScript(s, 'Cible : shop')).toBe(
      '-- Cible : shop\n\n-- [DANGER] Perte de données\nALTER TABLE a\nDROP COLUMN x;\n\n-- DROP TABLE b;\n',
    )
  })

  it('builds a safe file name', () => {
    expect(sqlFileName('my db/prod', new Date(2026, 0, 5, 9, 7))).toBe('migration-my_db_prod-20260105-0907.sql')
    expect(sqlFileName('', new Date(2026, 11, 31, 23, 59))).toBe('migration-target-20261231-2359.sql')
  })
})
