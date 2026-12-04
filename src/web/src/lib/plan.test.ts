import { describe, it, expect } from 'vitest'
import type { Plan, PlanNode } from '@/api/plan'
import { explainTarget, formatCount, formatMs, heat, hotNodes, initialExpanded, planMetric } from './plan'

function node(id: number, costShare: number | null, children: PlanNode[] = [], extra: Partial<PlanNode> = {}): PlanNode {
  return {
    id, operation: `op${id}`, relation: null, index: null, details: [], estimatedRows: null, actualRows: null, loops: null,
    startupCost: null, totalCost: null, selfCost: null, costShare, actualTimeMs: null, selfTimeMs: null, timeShare: null,
    warnings: [], props: {}, children, ...extra,
  }
}

function plan(root: PlanNode, extra: Partial<Plan> = {}): Plan {
  return {
    format: 'postgresql-json', analyzed: false, root, totalCost: 100, totalTimeMs: null, planningTimeMs: null,
    executionTimeMs: null, nodeCount: 0, raw: '[]', rawFormat: 'json', ...extra,
  }
}

describe('plan helpers', () => {
  // 0 Hash Join (10 %) → 1 Seq Scan (70 %), 2 Hash (5 %) → 3 Index Scan (15 %)
  const tree = node(0, 0.1, [node(1, 0.7), node(2, 0.05, [node(3, 0.15)])])

  it('ranks the most expensive nodes above the threshold', () => {
    expect([...hotNodes(plan(tree))]).toEqual([1, 3])
    expect([...hotNodes(plan(tree), 1)]).toEqual([1])
  })

  it('uses measured time when analyzed, else cost, else nothing', () => {
    expect(planMetric(plan(tree))).toBe('cost')
    expect(planMetric(plan(tree, { analyzed: true, totalTimeMs: 12 }))).toBe('time')
    expect(planMetric(plan(tree, { totalCost: null }))).toBeNull()
    expect(hotNodes(plan(tree, { totalCost: null })).size).toBe(0)
    // Time shares are null in this tree: nothing is hot once time drives the bars.
    expect(hotNodes(plan(tree, { analyzed: true, totalTimeMs: 12 })).size).toBe(0)
  })

  it('expands the path to deep hot or warned nodes', () => {
    const deep = node(0, 0, [node(1, 0, [node(2, 0, [node(3, 0.9)])]), node(4, 0, [node(5, 0, [], { warnings: [{ kind: 'diskSort' }] })])])
    const open = initialExpanded(plan(deep), 1)
    expect([...open].sort()).toEqual([0, 1, 2, 4])
  })

  it('maps shares to heat levels', () => {
    expect([0, 0.05, 0.12, 0.3, 0.8].map(heat)).toEqual([0, 1, 2, 3, 4])
  })

  it('formats counts and durations compactly', () => {
    expect(formatCount(null)).toBe('—')
    expect(formatCount(42)).toBe('42')
    expect(formatCount(12.3456)).toBe('12.3')
    expect(formatCount(123_456)).toBe('123k')
    expect(formatCount(2_500_000)).toBe('2.5M')
    expect(formatMs(0.1234)).toBe('0.12 ms')
    expect(formatMs(1500)).toBe('1.5 s')
  })

  it('explains the selection, else the first statement', () => {
    expect(explainTarget('postgresql', 'SELECT 1; SELECT 2;')).toBe('SELECT 1')
    expect(explainTarget('postgresql', 'SELECT 1; SELECT 2;', '  SELECT 2  ')).toBe('SELECT 2')
    expect(explainTarget('postgresql', '   ')).toBe('')
  })
})
