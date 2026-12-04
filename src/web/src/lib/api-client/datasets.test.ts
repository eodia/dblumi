import { describe, it, expect } from 'vitest'
import {
  detectDelimiter, mergeTables, moveColumn, parseClipboard, parseCsvDataset, parseDatasetText, parseDelimited, parseJsonDataset,
  pasteBlock, rowData, rowSummary, toCsv, uniqueColumnNames,
} from './datasets'
import { summarize, toHtmlReport, toJUnitXml, type RunReport } from './run-report'

describe('dataset parsing', () => {
  it('detects the delimiter of the first line, outside quotes', () => {
    expect(detectDelimiter('a;b;c\n1,2;3')).toBe(';')
    expect(detectDelimiter('"x;y",b,c')).toBe(',')
    expect(detectDelimiter('a\tb\n1\t2')).toBe('\t')
    expect(detectDelimiter('single')).toBe(',')
  })

  it('parses quoted fields with delimiters, escaped quotes and line breaks', () => {
    expect(parseDelimited('a,"b,c","say ""hi"""\r\n1,"multi\nline",3\n\n', ',')).toEqual([
      ['a', 'b,c', 'say "hi"'],
      ['1', 'multi\nline', '3'],
    ])
    expect(parseDelimited('\ufeffx;y\n;', ';')).toEqual([['x', 'y'], ['', '']])
  })

  it('reads a CSV file with a header, padding short rows and fixing column names', () => {
    expect(parseCsvDataset('email;motDePasse;email\na@b.c;secret\n')).toEqual({
      columns: ['email', 'motDePasse', 'email_2'],
      rows: [['a@b.c', 'secret', '']],
    })
    expect(uniqueColumnNames([' ', 'x', 'x'])).toEqual(['col1', 'x', 'x_2'])
  })

  it('reads a JSON array of objects (or an object holding one)', () => {
    expect(parseJsonDataset('[{"a":1,"b":true},{"b":null,"c":{"d":2}}]')).toEqual({
      columns: ['a', 'b', 'c'],
      rows: [['1', 'true', ''], ['', '', '{"d":2}']],
    })
    expect(parseJsonDataset('{"items":[{"x":"y"}]}')).toEqual({ columns: ['x'], rows: [['y']] })
    expect(() => parseJsonDataset('{"a":1}')).toThrow()
    expect(parseDatasetText('[{"k":"v"}]', null)).toEqual({ columns: ['k'], rows: [['v']] })
    expect(parseDatasetText('k,v\n1,2', null)).toEqual({ columns: ['k', 'v'], rows: [['1', '2']] })
  })

  it('reads a block pasted from a spreadsheet', () => {
    expect(parseClipboard('a\tb\r\n1\t\r\n')).toEqual([['a', 'b'], ['1', '']])
    expect(parseClipboard('one\ntwo')).toEqual([['one'], ['two']])
    expect(parseClipboard('x;y\n1;2')).toEqual([['x', 'y'], ['1', '2']])
  })
})

describe('dataset edits', () => {
  const table = { columns: ['a', 'b'], rows: [['1', '2']] }

  it('pastes a block, growing rows and columns', () => {
    expect(pasteBlock(table, { row: 0, col: 1 }, [['x', 'y'], ['z', 'w']])).toEqual({
      columns: ['a', 'b', 'col3'],
      rows: [['1', 'x', 'y'], ['', 'z', 'w']],
    })
    expect(pasteBlock({ columns: [], rows: [] }, { row: 0, col: 0 }, [['email', 'pwd'], ['a', 'b']])).toEqual({
      columns: ['email', 'pwd'],
      rows: [['a', 'b']],
    })
  })

  it('replaces or appends imported rows by column name', () => {
    const incoming = { columns: ['b', 'c'], rows: [['3', '4']] }
    expect(mergeTables(table, incoming, 'replace')).toEqual(incoming)
    expect(mergeTables(table, incoming, 'append')).toEqual({ columns: ['a', 'b', 'c'], rows: [['1', '2', ''], ['', '3', '4']] })
  })

  it('moves a column with its values', () => {
    expect(moveColumn({ columns: ['a', 'b', 'c'], rows: [['1', '2', '3']] }, 0, 2)).toEqual({ columns: ['b', 'c', 'a'], rows: [['2', '3', '1']] })
  })

  it('exports CSV that parses back to the same table', () => {
    const t = { columns: ['n', 'note'], rows: [['1', 'a,"b"\nc']] }
    const csv = toCsv(t)
    expect(csv).toBe('n,note\r\n1,"a,""b""\nc"\r\n')
    expect(parseCsvDataset(csv)).toEqual(t)
  })

  it('builds the iteration variables and their summary', () => {
    const data = rowData(['email', 'pwd'], ['a@b.c'])
    expect(data).toEqual({ email: 'a@b.c', pwd: '' })
    expect(rowSummary(data)).toBe('email=a@b.c, pwd=')
    expect(rowSummary({ k: 'x'.repeat(50) }, 10)).toBe('k=xxxxxxx…')
  })
})

describe('run report', () => {
  const report: RunReport = {
    title: 'Users & <login>',
    startedAt: '2026-01-01T00:00:00.000Z',
    durationMs: 1500,
    iterations: [
      { index: 0, data: { email: 'a@b.c' }, entries: [
        { name: 'Login', method: 'POST', url: 'http://x/login', status: 200, durationMs: 120, checks: [{ name: 'status 200', passed: true }] },
      ] },
      { index: 1, data: { email: 'bad' }, entries: [
        { name: 'Login', method: 'POST', url: 'http://x/login', status: 401, durationMs: 80, checks: [{ name: 'status 200', passed: false, error: 'expected 401 to equal 200' }] },
        { name: 'Delete', method: 'DELETE', url: 'http://x/u', status: null, durationMs: 0, skipped: 'read only', checks: [] },
      ] },
    ],
  }

  it('summarizes requests and checks', () => {
    expect(summarize(report.iterations)).toEqual({ requests: 3, passed: 1, failed: 1, skipped: 1, checks: 2, checksPassed: 1 })
  })

  it('writes JUnit XML with one suite per iteration', () => {
    const out = toJUnitXml(report)
    expect(out).toContain('<testsuites name="Users &amp; &lt;login&gt;" tests="3" failures="1" skipped="1" time="1.500">')
    expect(out).toContain('<testsuite name="Users &amp; &lt;login&gt; #2 (email=bad)" tests="2" failures="1" skipped="1"')
    expect(out).toContain('<failure message="status 200" type="assertion">expected 401 to equal 200</failure>')
    expect(out).toContain('<skipped message="read only"/>')
  })

  it('writes an escaped standalone HTML page', () => {
    const out = toHtmlReport(report, { lang: 'en', iteration: 'Iteration', requests: 'Requests', passed: 'Passed', failed: 'Failed', skipped: 'Skipped', checks: 'Tests', duration: 'Duration', startedAt: 'Started' })
    expect(out).toContain('<title>Users &amp; &lt;login&gt;</title>')
    expect(out).toContain('Iteration #2 (email=bad)')
    expect(out).not.toContain('<script')
  })
})
