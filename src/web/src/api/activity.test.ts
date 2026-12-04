import { describe, expect, it } from 'vitest'
import { blockingChains, formatDuration } from './activity'

describe('blockingChains', () => {
  it('walks from the root blocker down to every waiter', () => {
    const chains = blockingChains([
      { blockedId: '2', blockingId: '1' },
      { blockedId: '3', blockingId: '2' },
      { blockedId: '4', blockingId: '1' },
    ])
    expect(chains).toEqual([['1', '2', '3'], ['1', '4']])
  })

  it('stops on deadlock cycles', () => {
    expect(blockingChains([
      { blockedId: '1', blockingId: '2' },
      { blockedId: '2', blockingId: '1' },
    ])).toEqual([['1', '2']])
  })

  it('is empty without waits', () => {
    expect(blockingChains([])).toEqual([])
  })
})

describe('formatDuration', () => {
  it('scales the unit', () => {
    expect(formatDuration(null)).toBe('—')
    expect(formatDuration(120)).toBe('120 ms')
    expect(formatDuration(4200)).toBe('4.2 s')
    expect(formatDuration(185_000)).toBe('3 min 05 s')
    expect(formatDuration(3_720_000)).toBe('1 h 02 min')
  })
})
