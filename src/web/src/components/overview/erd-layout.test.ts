import { describe, it, expect } from 'vitest'
import { autoLayout, erdToSvg, NODE_W } from './erd-layout'

describe('autoLayout', () => {
  it('places referenced tables to the left of the tables referencing them', () => {
    const boxes = [{ id: 'lines', height: 100 }, { id: 'orders', height: 100 }, { id: 'customers', height: 100 }, { id: 'misc', height: 50 }]
    const pos = autoLayout(boxes, [{ from: 'lines', to: 'orders' }, { from: 'orders', to: 'customers' }])
    expect(pos['customers']!.x).toBeLessThan(pos['orders']!.x)
    expect(pos['orders']!.x).toBeLessThan(pos['lines']!.x)
    expect(pos['misc']!.x).toBe(pos['customers']!.x)
    expect(pos['misc']!.y).not.toBe(pos['customers']!.y)
  })

  it('survives cycles and self references', () => {
    const pos = autoLayout([{ id: 'a', height: 10 }, { id: 'b', height: 10 }], [{ from: 'a', to: 'b' }, { from: 'b', to: 'a' }, { from: 'a', to: 'a' }])
    expect(Object.keys(pos).sort()).toEqual(['a', 'b'])
  })
})

describe('erdToSvg', () => {
  it('draws escaped tables and links inside the bounding box', () => {
    const { svg, width } = erdToSvg(
      [
        { id: 'a', name: 'a<b>', x: 0, y: 0, columns: [{ name: 'id', type: 'int', pk: true, fk: false }], more: 0 },
        { id: 'b', name: 'b', x: 400, y: 0, columns: [], more: 2 },
      ],
      [{ from: 'b', to: 'a', label: 'a_id' }],
      { background: '#fff', card: '#fff', header: '#eee', border: '#ccc', text: '#000', muted: '#666', pk: '#fa0', fk: '#08f', edge: '#999' },
    )
    expect(svg).toContain('a&lt;b&gt;')
    expect(svg).toContain('marker-end="url(#arrow)"')
    expect(svg).toContain('+ 2')
    expect(width).toBe(400 + NODE_W + 48)
  })
})
