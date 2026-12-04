import { describe, expect, it } from 'vitest'
import { fitReplacement, locateExecuted, statementAt } from './sql-locate'
import { splitSqlStatements } from './sql-split'

const doc = 'SELECT 1;\n\nSELECT *\nFROM users;\n\nSELECT 3'
const statements = splitSqlStatements(doc)

describe('statementAt', () => {
  it('returns the statement under the cursor', () => {
    expect(statementAt(doc, statements, doc.indexOf('FROM'))?.text).toContain('FROM users')
    expect(statementAt(doc, statements, 0)?.text).toMatch(/^SELECT 1/)
    expect(statementAt(doc, statements, doc.length)?.text).toMatch(/^SELECT 3/)
  })

  it('falls back to the previous statement between two of them', () => {
    expect(statementAt(doc, statements, doc.indexOf('\n\nSELECT *') + 1)?.text).toMatch(/^SELECT 1/)
  })

  it('is null on an empty document', () => {
    expect(statementAt('  ', splitSqlStatements('  '), 0)).toBeNull()
  })
})

describe('locateExecuted', () => {
  it('finds the executed statement, the whole text otherwise', () => {
    const r = locateExecuted(doc, 'SELECT *\nFROM users')
    expect(doc.slice(r.from, r.to)).toBe('SELECT *\nFROM users')
    expect(locateExecuted(doc, 'SELECT 42')).toEqual({ from: 0, to: doc.length })
  })

  it('picks the occurrence nearest to the hint', () => {
    const twice = 'SELECT x;\nSELECT x;'
    expect(locateExecuted(twice, 'SELECT x', 12).from).toBe(10)
    expect(locateExecuted(twice, 'SELECT x', 0).from).toBe(0)
  })
})

describe('fitReplacement', () => {
  it('drops the semicolon the document already has', () => {
    const r = locateExecuted(doc, 'SELECT *\nFROM users')
    expect(fitReplacement(doc, r, 'SELECT * FROM "users";')).toBe('SELECT * FROM "users"')
    expect(fitReplacement('SELECT 2', { from: 0, to: 8 }, 'SELECT 1;')).toBe('SELECT 1;')
  })
})
