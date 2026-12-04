import { describe, expect, it } from 'vitest'
import type { CompareStatement } from '@/api/compare'
import { maxRisk, risksByObject, statementsForObjects } from './risk'

const st = (id: string, object: string, level?: 'info' | 'warning' | 'danger'): CompareStatement => ({
  id,
  sql: `-- ${id}`,
  kind: 'x',
  object,
  commented: false,
  risk: level ? { level, message: id } : null,
})

const statements = [
  st('pragma-off', ''),
  st('a1', 'main.a', 'info'),
  st('b1', 'main.b', 'danger'),
  st('a2', 'main.a', 'warning'),
  st('pragma-on', ''),
]

describe('compare risk helpers', () => {
  it('takes the most severe level', () => {
    expect(maxRisk([])).toBeNull()
    expect(maxRisk([st('x', 'o')])).toBeNull()
    expect(maxRisk(statements)).toBe('danger')
    expect(maxRisk(statements.slice(0, 2))).toBe('info')
  })

  it('counts statements and risks by object', () => {
    const m = risksByObject(statements)
    expect(m.get('main.a')).toEqual({ count: 2, risk: 'warning' })
    expect(m.get('main.b')).toEqual({ count: 1, risk: 'danger' })
    expect(m.has('')).toBe(false)
  })

  it('filters by bare or qualified names and keeps object-less statements around them', () => {
    expect(statementsForObjects(statements, null, 'main')).toBe(statements)
    expect(statementsForObjects(statements, ['a'], 'main').map((s) => s.id)).toEqual(['pragma-off', 'a1', 'a2', 'pragma-on'])
    expect(statementsForObjects(statements, ['main.b'], 'main').map((s) => s.id)).toEqual(['pragma-off', 'b1', 'pragma-on'])
    expect(statementsForObjects(statements, [], 'main')).toEqual([])
    expect(statementsForObjects(statements, ['zzz'], 'main')).toEqual([])
  })
})
